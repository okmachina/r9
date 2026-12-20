//! A shell that runs simple commands as Plan 9's rc does: it prompts "% ",
//! reads a command, splits it into words with rc's quotes and comments,
//! finds the program as rc's searchpath does, and forks, execs and waits.
//! A failed exec prints the word and the error, as rc's Execute, and a
//! command's failing status prints nothing, as in rc.  At the end of its
//! input, it exits with the last command's status.  rc's `;` runs commands
//! in sequence, `&` runs one in the background, `await` reaps a background
//! one, `cd` changes the shell's own current directory, as rc's
//! builtin does, `<`, `>` and `>>` redirect, and `$name` expands a variable which
//! `name=value` sets.  rc's other syntax isn't built, so it isn't called rc.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::vec::Vec;
use libc::{
    ERRMAX, Errstr, Lines, OREAD, OTRUNC, OWRITE, chdir, close, create, dup, entries, exec, exits,
    fork, fprint, open, pipe, read, rerrstr, seek, wait, werrstr, write,
};
use sh::{MAXSTAGES, MAXVALUE, ParseOut, Parsed, Stage, Vars, assignment, cd_target, file, parse};

/// The longest command, its lines together, as a Biobuf's.
const CMDSIZE: usize = 8 * 1024;

/// The most background exits the shell keeps for `await` to report: a
/// foreground wait reaps any child, so one it wasn't waiting for is kept
/// here rather than lost.
const MAXREAPED: usize = 8;

/// A background child's exit, as wait reports it: its pid and its status.
#[derive(Clone, Copy)]
struct Reaped {
    pid: i32,
    msg: [u8; ERRMAX],
    len: usize,
}

/// The shell's state, kept across commands: its variables, and the
/// background exits a foreground wait reaped that `await` hasn't reported.
struct Shell {
    vars: Vars,
    reaped: [Reaped; MAXREAPED],
    nreaped: usize,
}

impl Shell {
    fn new() -> Self {
        Shell {
            vars: Vars::new(),
            reaped: [Reaped { pid: 0, msg: [0; ERRMAX], len: 0 }; MAXREAPED],
            nreaped: 0,
        }
    }

    /// Keep a background child's exit for `await`, if there's room.
    fn keep(&mut self, pid: i32, msg: &[u8]) {
        if self.nreaped >= MAXREAPED {
            return;
        }
        let r = &mut self.reaped[self.nreaped];
        r.pid = pid;
        let n = msg.len().min(ERRMAX);
        r.msg[..n].copy_from_slice(&msg[..n]);
        r.len = n;
        self.nreaped += 1;
    }

    /// Take a kept exit for `pid` out of the reaped queue, if it's there.
    fn take(&mut self, pid: i32) -> Option<[u8; ERRMAX]> {
        let i = self.reaped[..self.nreaped].iter().position(|r| r.pid == pid)?;
        let r = self.reaped[i];
        self.nreaped -= 1;
        self.reaped[i] = self.reaped[self.nreaped];
        let mut msg = [0; ERRMAX];
        msg[..r.len].copy_from_slice(&r.msg[..r.len]);
        Some(msg)
    }

    /// Wait for a child, keeping one that isn't `pid`, as rc's Waitfor
    /// does when it reaps a background job while waiting for another.
    /// Return the waited-for child's exit, or none if there's no child.
    /// One already reaped and kept is taken first, so a stage that exited
    /// while another was waited for is found, not waited for again.
    fn wait_for(&mut self, pid: i32) -> Option<[u8; ERRMAX]> {
        if let Some(msg) = self.take(pid) {
            return Some(msg);
        }
        while let Some(w) = wait() {
            if w.pid == pid {
                let mut msg = [0; ERRMAX];
                let n = w.msg().len().min(ERRMAX);
                msg[..n].copy_from_slice(&w.msg()[..n]);
                return Some(msg);
            }
            self.keep(w.pid, w.msg());
        }
        None
    }

    /// Wait for any child, as `await` does: first one already reaped and
    /// kept, else the next to exit.  Return its pid and status.
    fn await_any(&mut self) -> Option<(i32, [u8; ERRMAX])> {
        if self.nreaped > 0 {
            self.nreaped -= 1;
            let r = self.reaped[self.nreaped];
            let mut msg = [0; ERRMAX];
            msg[..r.len].copy_from_slice(&r.msg[..r.len]);
            return Some((r.pid, msg));
        }
        wait().map(|w| {
            let mut msg = [0; ERRMAX];
            let n = w.msg().len().min(ERRMAX);
            msg[..n].copy_from_slice(&w.msg()[..n]);
            (w.pid, msg)
        })
    }
}

/// Copy as much of `src` as fits into `dst`, and return how much.
fn copy(dst: &mut [u8], src: &[u8]) -> usize {
    let n = src.len().min(dst.len());
    dst[..n].copy_from_slice(&src[..n]);
    n
}

/// The length of the status in `status`, up to its first NUL.
fn status_len(status: &[u8; ERRMAX]) -> usize {
    status.iter().position(|&b| b == 0).unwrap_or(ERRMAX)
}

/// Set the shell's `status` variable to `status`, as rc's is the last
/// command's status, in /env as in the cache.
fn set_status(sh: &mut Shell, status: &[u8]) {
    sh.vars.set(b"status", status);
    env_set(b"status", status);
}

/// The path of the variable `name` in /env, written into `buf`, or
/// none if it won't fit.
fn env_path<'a>(name: &[u8], buf: &'a mut [u8; 160]) -> Option<&'a core::ffi::CStr> {
    let n = 5 + name.len();
    if n >= buf.len() {
        return None;
    }
    buf[..5].copy_from_slice(b"/env/");
    buf[5..n].copy_from_slice(name);
    buf[n] = 0;
    core::ffi::CStr::from_bytes_with_nul(&buf[..=n]).ok()
}

/// Set the variable `name` to `value` in /env, creating it if it
/// isn't there, as rc's assignment writes its environment group.
/// A failure is silent: the cache still holds it for expansion,
/// and a shell whose /env is gone still runs commands.
fn env_set(name: &[u8], value: &[u8]) {
    let mut buf = [0; 160];
    let Some(path) = env_path(name, &mut buf) else {
        return;
    };
    let mut fd = open(path, OWRITE | OTRUNC);
    if fd < 0 {
        fd = create(path, OWRITE, 0o666);
    }
    if fd < 0 {
        return;
    }
    write(fd, value);
    close(fd);
}

/// Reload the shell's variables from /env, as rc reads its
/// environment group: every file there is a variable, and one
/// removed there stops expanding.  A failure to open /env leaves
/// the cache as it is.
fn env_load(vars: &mut Vars) {
    let fd = open(c"/env", OREAD);
    if fd < 0 {
        return;
    }
    let mut dir = [0u8; 8192];
    let mut len = 0;
    loop {
        let n = read(fd, &mut dir[len..]);
        if n <= 0 {
            break;
        }
        len += n as usize;
        if len == dir.len() {
            break;
        }
    }
    close(fd);
    // The names first, as entries borrows the buffer they came in.
    let names: Vec<Vec<u8>> =
        entries(&dir[..len]).into_iter().filter(|e| !e.is_dir).map(|e| e.name.to_vec()).collect();
    vars.clear();
    for name in &names {
        let mut buf = [0; 160];
        let Some(path) = env_path(name, &mut buf) else {
            continue;
        };
        let fd = open(path, OREAD);
        if fd < 0 {
            continue;
        }
        let mut value = [0u8; MAXVALUE];
        let mut vlen = 0;
        loop {
            let n = read(fd, &mut value[vlen..]);
            if n <= 0 {
                break;
            }
            vlen += n as usize;
            if vlen == value.len() {
                break;
            }
        }
        close(fd);
        vars.set(name, &value[..vlen]);
    }
}

/// Apply one redirect in the child, as rc's does before exec: open its
/// file and dup it onto its descriptor, `<` onto stdin, `>` and `>>` onto
/// stdout, `>>` seeking to the end first.  An output redirect creates
/// the file when it isn't there, as rc's does, and only then, so any
/// other failure keeps the open's error.  Return false, having said
/// why, if it fails, and the command doesn't run.
fn redirect_one(words: &[u8], r: &sh::Redirect) -> bool {
    let name = &words[r.file as usize..];
    let name = match core::ffi::CStr::from_bytes_until_nul(name) {
        Ok(n) => n,
        Err(_) => {
            fprint(2, format_args!("sh: bad redirect\n"));
            return false;
        }
    };
    let mode = match r.fd {
        0 => OREAD,
        _ => OWRITE | if r.append { 0 } else { OTRUNC },
    };
    let mut fd = open(name, mode);
    if fd < 0 && r.fd != 0 {
        // The error carries the name, quoted, ahead of the string:
        // "'/bin/new' file does not exist", or the bare string.
        let mut err = [0; ERRMAX];
        rerrstr(&mut err);
        let err = &err[..err.iter().position(|&b| b == 0).unwrap_or(0)];
        if err.ends_with(b"file does not exist") {
            fd = create(name, OWRITE, 0o666);
        }
    }
    if fd < 0 {
        let mut err = [0; ERRMAX];
        rerrstr(&mut err);
        let err = &err[..err.iter().position(|&b| b == 0).unwrap_or(0)];
        fprint(2, format_args!("sh: {}: ", name.to_str().unwrap_or("?")));
        write(2, err);
        write(2, b"\n");
        return false;
    }
    if r.append && seek(fd, 0, 2) < 0 {
        close(fd);
        fprint(2, format_args!("sh: can't seek\n"));
        return false;
    }
    if dup(fd, r.fd as i32) < 0 {
        close(fd);
        fprint(2, format_args!("sh: can't redirect\n"));
        return false;
    }
    close(fd);
    true
}

/// Apply a job's redirects in the child, as rc's does before exec.  Return
/// false, having said why, if one fails, and the command doesn't run.
fn redirect(words: &[u8], out: &ParseOut) -> bool {
    out.redirects().iter().all(|r| redirect_one(words, r))
}

/// Run the command whose words are `stage`, as rc's Xsimple: fork, then
/// in the child apply the job's redirects and exec it, and in the parent
/// wait for it, as rc's Waitfor, setting `status` to its exit's.  Return
/// the status's length.  Failing to fork, it's rc's "try again".
fn run(sh: &mut Shell, words: &[u8], stage: &Stage, out: &ParseOut, status: &mut [u8]) -> usize {
    let pid = fork();
    if pid < 0 {
        fprint(2, format_args!("sh: try again: {Errstr}\n"));
        return copy(status, b"try again");
    }
    if pid == 0 {
        if !redirect(words, out) {
            exits("can't redirect");
        }
        execute(&words[stage.offset as usize..], stage.count as usize);
    }
    match sh.wait_for(pid) {
        Some(msg) => copy(status, &msg[..status_len(&msg)]),
        None => 0,
    }
}

/// Run a job in the background, as rc's `&`: fork, and in the child apply
/// the job's redirects and exec it; the parent doesn't wait, so the shell
/// goes on to the next command at once.  Return the status's length, which
/// is none, as a background command's exit isn't the shell's status yet.
fn run_background(words: &[u8], stage: &Stage, out: &ParseOut, status: &mut [u8]) -> usize {
    let pid = fork();
    if pid < 0 {
        fprint(2, format_args!("sh: try again: {Errstr}\n"));
        return copy(status, b"try again");
    }
    if pid == 0 {
        if !redirect(words, out) {
            exits("can't redirect");
        }
        execute(&words[stage.offset as usize..], stage.count as usize);
    }
    0
}

/// Run a pipeline, as rc's Xpipe: for each joint, make a pipe; fork a
/// process per stage, wiring the pipe ends onto stdin and stdout; and wait
/// for all the stages, setting `status` to the last stage's exit.  Return
/// the status's length.  The leftmost stage reads the shell's stdin, the
/// rightmost writes its stdout.  A `<` redirects the first stage's stdin
/// and a `>` or `>>` the last stage's stdout, as rc's does.  A failing pipe
/// or fork is rc's "try again": the pipe ends are closed and the stages
/// already forked are left to be reaped by the next wait, rather than
/// waited for here, since a stage reading the shell's stdin would hang
/// the wait.
fn run_pipeline(
    sh: &mut Shell,
    words: &[u8],
    stages: &[Stage],
    out: &ParseOut,
    status: &mut [u8],
) -> usize {
    let nstages = stages.len();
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
            // A redirect on the first stage's stdin, or the last stage's
            // stdout, as rc's does for a pipeline.
            let mut ok = true;
            for r in out.redirects() {
                let applies = (r.fd == 0 && i == 0) || (r.fd != 0 && i == nstages - 1);
                if applies && !redirect_one(words, r) {
                    ok = false;
                    break;
                }
            }
            if !ok {
                exits("can't redirect");
            }
            execute(&words[stages[i].offset as usize..], stages[i].count as usize);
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
    // Wait for all the stages, in order, keeping the last stage's status.
    // A wait reaps any child, so one that exits early is kept by wait_for
    // and taken when its turn comes.
    let mut slen = 0;
    for (i, &pid) in pids[..nstages].iter().enumerate() {
        match sh.wait_for(pid) {
            Some(msg) => {
                if i == nstages - 1 {
                    slen = copy(status, &msg[..status_len(&msg)]);
                }
            }
            None => break,
        }
    }
    slen
}

/// Run a pipeline in the background: fork a process per stage, wiring the
/// pipe ends, and wait for none of them, as `&` does.
fn run_pipeline_background(
    words: &[u8],
    stages: &[Stage],
    out: &ParseOut,
    status: &mut [u8],
) -> usize {
    let nstages = stages.len();
    let mut prev = -1;
    for i in 0..nstages {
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
            // A redirect on the first stage's stdin, or the last stage's
            // stdout, as rc's does for a pipeline.
            let mut ok = true;
            for r in out.redirects() {
                let applies = (r.fd == 0 && i == 0) || (r.fd != 0 && i == nstages - 1);
                if applies && !redirect_one(words, r) {
                    ok = false;
                    break;
                }
            }
            if !ok {
                exits("can't redirect");
            }
            execute(&words[stages[i].offset as usize..], stages[i].count as usize);
        }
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
    0
}

/// Exec the command, in the child, as rc's Execute, then, if that fails, say
/// why and exit, as rc's execforkexec does.  The heap the words' array uses
/// is the child's, so it goes when the child does.
fn execute(words: &[u8], n: usize) -> ! {
    let argv: Vec<_> = sh::words(words, n).collect();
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

/// The words of a stage after its leading assignments, if any: a command
/// of only assignments has none, and a command with none has them all.
/// Return the words, and how many leading ones were assignments.
fn after_assignments<'a>(words: &'a [u8], stage: &Stage) -> (Vec<&'a core::ffi::CStr>, usize) {
    let all: Vec<_> = sh::words(&words[stage.offset as usize..], stage.count as usize).collect();
    let mut n = 0;
    while n < all.len() && assignment(all[n].to_bytes()).is_some() {
        n += 1;
    }
    (all, n)
}

/// Run one job of a parsed command line, as rc does: an assignment sets
/// the variables, `await` reaps a background child, `cd` changes the
/// shell's current directory, and anything else
/// runs, in the background if it has `&`, else in the foreground, with
/// the shell's status set to its exit's.  Return the status's length.
fn run_job(sh: &mut Shell, words: &[u8], out: &ParseOut, status: &mut [u8]) -> usize {
    let stages = out.stages();
    if stages.is_empty() {
        return 0;
    }
    // Assignments leading the first stage set the variables, as rc's do:
    // a command of only assignments sets them and runs nothing.
    let (first_words, nassign) = after_assignments(words, &stages[0]);
    if nassign > 0 {
        for w in &first_words[..nassign] {
            if let Some((name, vstart)) = assignment(w.to_bytes()) {
                let value = &w.to_bytes()[vstart..];
                sh.vars.set(name, value);
                env_set(name, value);
            }
        }
        if nassign == first_words.len() && stages.len() == 1 {
            return 0;
        }
    }
    // `await`, rc's builtin: reap a background child and say how it
    // exited, `pid status`, as rc's does.
    if stages.len() == 1
        && first_words.len() - nassign == 1
        && first_words[nassign].to_bytes() == b"await"
    {
        match sh.await_any() {
            Some((pid, msg)) => {
                let m = &msg[..status_len(&msg)];
                fprint(2, format_args!("{pid} "));
                write(2, m);
                write(2, b"\n");
                return copy(status, m);
            }
            None => return 0,
        }
    }
    // `cd`, rc's builtin: change the shell's own current directory,
    // in this process, not a forked child's, so the commands after it
    // resolve their relative names from there, as their rfork
    // inherits it.  A background or pipelined cd is not the builtin,
    // as rc forks those, so it goes to the search below and fails
    // there, there being no /bin/cd.  No argument is the root, where
    // rc goes home and r9 has none yet (see cd_target).  A failure
    // prints the directory and the error, as a failed exec prints
    // its word, and is the status.
    if stages.len() == 1 && !out.background && first_words[nassign].to_bytes() == b"cd" {
        let args = &first_words[nassign + 1..];
        let slen = match cd_target(args) {
            None => {
                fprint(2, format_args!("cd: usage: cd [dir]\n"));
                copy(status, b"usage")
            }
            Some(dir) => {
                let dir = dir.unwrap_or(c"/");
                if chdir(dir) == 0 {
                    0
                } else {
                    let name = dir.to_string_lossy();
                    fprint(2, format_args!("cd: {name}: {Errstr}\n"));
                    let mut err = [0; ERRMAX];
                    rerrstr(&mut err);
                    copy(status, &err[..status_len(&err)])
                }
            }
        };
        set_status(sh, &status[..slen]);
        return slen;
    }
    // Run the command without its leading assignment words: the first
    // stage's words start after them.
    let mut stages_buf = [Stage { offset: 0, count: 0 }; MAXSTAGES];
    stages_buf[..stages.len()].copy_from_slice(stages);
    if nassign > 0 {
        let mut off = stages_buf[0].offset as usize;
        for w in &first_words[..nassign] {
            off += w.to_bytes().len() + 1;
        }
        stages_buf[0].offset = off as u16;
        stages_buf[0].count -= nassign as u16;
    }
    let stages = &stages_buf[..stages.len()];
    let slen = if stages.len() > 1 {
        if out.background {
            // A background pipeline: fork each stage as run_pipeline does
            // but wait for none of them.
            run_pipeline_background(words, stages, out, status)
        } else {
            run_pipeline(sh, words, stages, out, status)
        }
    } else if out.background {
        run_background(words, &stages[0], out, status)
    } else {
        run(sh, words, &stages[0], out, status)
    };
    set_status(sh, &status[..slen]);
    slen
}

#[unsafe(no_mangle)]
extern "C" fn main(_argc: usize, _argv: *const *const u8) {
    let mut sh = Shell::new();
    // The variables the shell was started with, from /env, as
    // rc's environment is its parent's group, copied or shared
    // as the fork that started it asked.
    env_load(&mut sh.vars);
    let mut lines = Lines::default();
    let mut cmd = [0u8; CMDSIZE];
    // The words parse packs, in a buffer of their own: an expansion can
    // make them longer than the input they came from.
    let mut words = [0u8; CMDSIZE];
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
        // A command that goes on to another line is read whole before any
        // of it runs, so a variable it sets isn't read before it's set.
        if matches!(parse(&cmd[..len], &sh.vars, &mut words, 0, 0), Parsed::More) {
            continue;
        }
        // Parse and run one job at a time, as rc does: a variable a job
        // sets is visible to the next job on the same line, since the next
        // job is only parsed once this one has run.
        let (mut pos, mut wpos) = (0, 0);
        loop {
            // Reload /env before parsing each job, so a variable
            // the last job set there — an assignment, or a
            // command writing /env itself — expands in this one.
            env_load(&mut sh.vars);
            match parse(&cmd[..len], &sh.vars, &mut words, pos, wpos) {
                Parsed::More => break,
                Parsed::Commands(out) => {
                    if out.is_job {
                        slen = run_job(&mut sh, &words, &out, &mut status);
                    }
                    pos = out.next;
                    wpos = out.next_w;
                    if pos >= len {
                        break;
                    }
                }
                Parsed::Unbuilt(c) => {
                    fprint(2, format_args!("sh: rc's {} isn't built\n", c as char));
                    break;
                }
                Parsed::EmptyStage => {
                    fprint(2, format_args!("sh: empty stage in pipeline\n"));
                    break;
                }
                Parsed::TooManyStages => {
                    fprint(2, format_args!("sh: too many stages in pipeline\n"));
                    break;
                }
                Parsed::TooManyRedirects => {
                    fprint(2, format_args!("sh: too many redirects\n"));
                    break;
                }
            }
        }
        len = 0;
    }
}
