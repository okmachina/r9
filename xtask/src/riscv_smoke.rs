//! Verify that the RISC-V kernel boots with OpenSBI and shuts down QEMU itself.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use super::{Result, SMOKE_TIMEOUT};

const BANNER: &str = "r9 from the Internet";
const BOOT_HART: &str = "Domain0 Boot HART = 0";
const DTB: &str = "DTB found at: 0x";
const QUICKFIT: &str = "quickfit misc unlink regression: ok";
const TRANSCRIPT_LINES: usize = 80;

pub(super) fn run(cmd: Command) -> Result<()> {
    check_boot(cmd, SMOKE_TIMEOUT)?;
    println!("RISC-V smoke: boot hart 0, device tree and SBI shutdown passed");
    Ok(())
}

fn check_boot(mut cmd: Command, timeout: Duration) -> Result<()> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{}: {e}", cmd.get_program().display()))?;

    let mut transcript = VecDeque::new();
    let result = (|| -> Result<()> {
        let stdout = child.stdout.take().ok_or("no stdout from QEMU")?;
        let (tx, rx) = mpsc::sync_channel(16);
        thread::spawn(move || {
            for line in BufReader::new(stdout).split(b'\n') {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });

        let deadline = Instant::now() + timeout;
        let mut stage = 0;
        loop {
            let remaining =
                deadline.checked_duration_since(Instant::now()).ok_or("timed out during boot")?;
            let bytes = match rx.recv_timeout(remaining) {
                Ok(line) => line?,
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => return Err("timed out during boot".into()),
            };
            let line = String::from_utf8_lossy(&bytes);
            let line = line.trim_end_matches('\r');
            if transcript.len() == TRANSCRIPT_LINES {
                transcript.pop_front();
            }
            transcript.push_back(line.to_owned());

            if line.to_ascii_lowercase().contains("panic") {
                return Err("kernel panic".into());
            }
            let checkpoint = if line == BANNER {
                1
            } else if line == BOOT_HART {
                2
            } else if let Some(addr) = line.strip_prefix(DTB) {
                if !u64::from_str_radix(addr, 16).is_ok_and(|addr| addr != 0) {
                    return Err("invalid device tree address".into());
                }
                3
            } else if line == QUICKFIT {
                4
            } else {
                continue;
            };
            if checkpoint != stage + 1 {
                return Err("boot checkpoints out of order".into());
            }
            stage = checkpoint;
        }

        // EOF does not imply that QEMU has actually shut down.
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or("timed out waiting for QEMU to shut down")?;
            thread::sleep(remaining.min(Duration::from_millis(10)));
        };
        if !status.success() {
            return Err(format!("QEMU exited with {status}").into());
        }
        if stage != 4 {
            return Err("QEMU exited before all boot checkpoints".into());
        }
        Ok(())
    })();

    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        for line in transcript {
            eprintln!("{line}");
        }
        return Err(format!("RISC-V smoke failed: {error}").into());
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const GOOD: &str =
        "printf '%s\r\n' 'r9 from the Internet' 'Domain0 Boot HART = 0' 'DTB found at: 0x8fe00000' 'quickfit misc unlink regression: ok'";

    fn check(script: &str, timeout: Duration) -> Result<()> {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        check_boot(command, timeout)
    }

    fn expect_failure(script: &str, reason: &str) {
        let error = check(script, Duration::from_secs(5)).unwrap_err().to_string();
        assert!(error.contains(reason), "{error}");
    }

    #[test]
    fn requires_ordered_checkpoints_and_clean_exit() {
        check(GOOD, Duration::from_secs(5)).unwrap();
        expect_failure("echo 'OpenSBI'; exit 0", "before all boot checkpoints");
        expect_failure("echo 'DTB found at: 0x8fe00000'", "out of order");
        expect_failure(&format!("{GOOD}; exit 1"), "QEMU exited with");
    }

    #[test]
    fn rejects_invalid_device_tree_and_late_panic() {
        expect_failure(&GOOD.replace("0x8fe00000", "0x0"), "invalid device tree address");
        expect_failure(&format!("{GOOD}; echo 'kernel panicked'"), "kernel panic");
    }

    #[test]
    fn times_out_even_after_serial_eof() {
        let error = check(&format!("{GOOD}; exec 1>&-; exec sleep 10"), Duration::from_millis(500))
            .unwrap_err()
            .to_string();
        assert!(error.contains("waiting for QEMU to shut down"), "{error}");
    }
}
