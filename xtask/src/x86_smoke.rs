//! Run the x86-64 kernel boot checks against a real QEMU serial console.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Instant;

use super::{Result, SMOKE_TIMEOUT};

const BREAKPOINT: &str = "trap BP";
const PROGRAM_ENTRY: &str = "x86-64 userspace: program-entry ABI verified";
const CHECKPOINTS: [&str; 15] = [
    "r9 from the Internet",
    "quickfit misc unlink regression: ok",
    "x86-64 boot memory: allocation round trip passed",
    "x86-64 userspace: installed allocated ELF mappings",
    "in a thread",
    "came out the other side of a context switch",
    BREAKPOINT,
    "returned from breakpoint trap",
    "x86-64 userspace: active leaf remap passed",
    "x86-64 userspace: selected independent page-table root",
    "x86-64 userspace: entering ELF",
    PROGRAM_ENTRY,
    "x86-64 userspace: SYSR1 round trip passed",
    "x86-64 userspace: restored kernel root and reclaimed probe frames",
    "x86-64 userspace: resumed original kernel context",
];
const TRANSCRIPT_LINES: usize = 80;

#[derive(Default)]
struct Checkpoints {
    next: usize,
}

impl Checkpoints {
    fn observe(&mut self, line: &str) -> std::result::Result<bool, &'static str> {
        let line = line.trim_end_matches('\r');
        if line.to_ascii_lowercase().contains("panic") {
            return Err("kernel panic");
        }
        if line.starts_with("trap ") && line != BREAKPOINT {
            return Err("unexpected trap");
        }
        if CHECKPOINTS.get(self.next) == Some(&line) {
            self.next += 1;
        } else if CHECKPOINTS.contains(&line) {
            return Err("boot checkpoints out of order");
        }
        Ok(self.next == CHECKPOINTS.len())
    }
}

pub(super) fn run(mut cmd: Command) -> Result<()> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("{}: {e}", cmd.get_program().display()))?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("x86-64 smoke: no stdout from QEMU".into());
    };

    let (tx, rx) = mpsc::sync_channel(16);
    let reader = thread::spawn(move || {
        for line in BufReader::new(stdout).split(b'\n') {
            if tx.send(line).is_err() {
                break;
            }
        }
    });

    let deadline = Instant::now() + SMOKE_TIMEOUT;
    let mut checkpoints = Checkpoints::default();
    let mut transcript = VecDeque::new();
    let result = loop {
        let now = Instant::now();
        if now >= deadline {
            break Err("timed out".to_string());
        }
        let bytes = match rx.recv_timeout(deadline - now) {
            Ok(Ok(bytes)) => bytes,
            Ok(Err(error)) => break Err(format!("reading serial console: {error}")),
            Err(mpsc::RecvTimeoutError::Timeout) => break Err("timed out".to_string()),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                break Err("QEMU closed its serial console early".to_string());
            }
        };
        let line = String::from_utf8_lossy(&bytes);
        let verdict = checkpoints.observe(&line);
        if transcript.len() == TRANSCRIPT_LINES {
            transcript.pop_front();
        }
        transcript.push_back(line.into_owned());
        match verdict {
            Ok(true) => break Ok(()),
            Ok(false) => {}
            Err(error) => break Err(error.to_string()),
        }
    };
    drop(rx);
    // The real x86-64 kernel deliberately idles rather than exiting QEMU.
    let _ = child.kill();
    let _ = child.wait();
    let _ = reader.join();

    match result {
        Ok(()) => {
            println!(
                "x86-64 smoke: boot, page allocation, context switch, breakpoint, active leaf remap, program entry, userspace syscall, teardown and kernel resume passed"
            );
            Ok(())
        }
        Err(error) => {
            for line in transcript {
                println!("{line}");
            }
            Err(format!("x86-64 smoke failed: {error}; expected {}", CHECKPOINTS[checkpoints.next])
                .into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_all_checkpoints_in_order() {
        let mut check = Checkpoints::default();
        assert_eq!(check.observe("SeaBIOS"), Ok(false));
        for (i, marker) in CHECKPOINTS.iter().enumerate() {
            assert_eq!(check.observe(&format!("{marker}\r")), Ok(i + 1 == CHECKPOINTS.len()));
        }
    }

    #[test]
    fn final_line_alone_does_not_pass() {
        let mut check = Checkpoints::default();
        assert_eq!(check.observe(CHECKPOINTS[0]), Ok(false));
        assert_eq!(
            check.observe(CHECKPOINTS[CHECKPOINTS.len() - 1]),
            Err("boot checkpoints out of order")
        );
    }

    #[test]
    fn reaching_syscall_checkpoint_without_entry_check_does_not_pass() {
        let mut check = Checkpoints::default();
        for &line in &CHECKPOINTS {
            if line == PROGRAM_ENTRY {
                continue;
            }
            if line == "x86-64 userspace: SYSR1 round trip passed" {
                assert_eq!(check.observe(line), Err("boot checkpoints out of order"));
                return;
            }
            assert_eq!(check.observe(line), Ok(false));
        }
        panic!("missing syscall checkpoint");
    }

    #[test]
    fn panic_or_other_traps_fail() {
        let mut check = Checkpoints::default();
        assert_eq!(check.observe("kernel panicked at boot"), Err("kernel panic"));
        assert_eq!(check.observe("trap PF"), Err("unexpected trap"));
    }
}
