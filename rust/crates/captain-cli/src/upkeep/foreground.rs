//! `capi daemon stop` for a daemon that launchd does not manage: one started with
//! `capi daemon run` (a test run, a terminal). The daemon writes `captaind.pid` in its home once
//! it owns the socket; only that process is signalled, never one found by name.

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

/// The file the daemon writes (captain-daemon `PidFile`).
pub const PID_FILE: &str = "captaind.pid";

/// What `stop` did.
#[derive(Debug, PartialEq, Eq)]
pub enum Stopped {
    /// It exited within the wait.
    Exited(u32),
    /// SIGTERM sent; still stopping its agents when the wait ran out.
    Stopping(u32),
}

/// The pid in `home/captaind.pid`, if it names a live `capi daemon run`. A pid file left by a
/// daemon that crashed may name a process that has since reused the pid: the command line check
/// keeps us from signalling it.
#[must_use]
pub fn daemon_pid(home: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(home.join(PID_FILE)).ok()?;
    let pid = parse_pid(&text)?;
    let out = Command::new("ps")
        .args(["-o", "command=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    is_daemon_command(&String::from_utf8_lossy(&out.stdout)).then_some(pid)
}

/// SIGTERM `pid` and wait up to `wait` for it to go. The daemon stops its agents first (§7.5),
/// so it can take a while; it is never sent SIGKILL here.
pub fn stop(pid: u32, wait: Duration) -> std::io::Result<Stopped> {
    let pid_s = pid.to_string();
    let st = Command::new("kill").args(["-TERM", &pid_s]).status()?;
    if !st.success() {
        // Gone between the check and the signal.
        return Ok(Stopped::Exited(pid));
    }
    let end = Instant::now() + wait;
    while Instant::now() < end {
        if !alive(&pid_s) {
            return Ok(Stopped::Exited(pid));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(if alive(&pid_s) {
        Stopped::Stopping(pid)
    } else {
        Stopped::Exited(pid)
    })
}

pub(super) fn alive(pid: &str) -> bool {
    // A zombie (our own child in a test) still answers kill -0; ps shows it as defunct.
    Command::new("ps")
        .args(["-o", "stat=", "-p", pid])
        .output()
        .is_ok_and(|o| {
            let stat = String::from_utf8_lossy(&o.stdout);
            let stat = stat.trim();
            !stat.is_empty() && !stat.starts_with('Z')
        })
}

fn parse_pid(text: &str) -> Option<u32> {
    text.trim().parse::<u32>().ok().filter(|p| *p > 1)
}

fn is_daemon_command(cmd: &str) -> bool {
    let words: Vec<&str> = cmd.split_whitespace().collect();
    words.windows(2).any(|w| w == ["daemon", "run"])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pid_file_text() {
        assert_eq!(parse_pid("4242\n"), Some(4242));
        assert_eq!(parse_pid(" 17 "), Some(17));
        assert_eq!(parse_pid("1"), None);
        assert_eq!(parse_pid("0"), None);
        assert_eq!(parse_pid("-3"), None);
        assert_eq!(parse_pid("abc"), None);
        assert_eq!(parse_pid(""), None);
    }

    #[test]
    fn only_a_daemon_run_command_counts() {
        assert!(is_daemon_command(
            "/Users/x/.captain/daemon/current/bin/capi daemon run\n"
        ));
        assert!(!is_daemon_command("/usr/bin/vim notes.txt"));
        assert!(!is_daemon_command("capi daemon stop"));
        assert!(!is_daemon_command(""));
    }

    #[test]
    fn no_pid_file_no_pid() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(daemon_pid(d.path()), None);
        std::fs::write(d.path().join(PID_FILE), "not a pid").unwrap();
        assert_eq!(daemon_pid(d.path()), None);
    }

    #[test]
    fn a_reused_pid_is_left_alone() {
        // Our own test process: alive, but not a daemon.
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(PID_FILE), std::process::id().to_string()).unwrap();
        assert_eq!(daemon_pid(d.path()), None);
    }
}
