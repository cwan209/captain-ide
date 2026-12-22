//! A git command of an earlier daemon that may still run: a daemon that is killed does not take its
//! git along, and the next one must not work on the same files at the same time.

use std::path::Path;
use std::time::Duration;

use nix::sys::signal::Signal;

use crate::supervisor::proc_tree::{ProcRow, command_line, list_processes, signal_group};

const POLL: Duration = Duration::from_millis(100);
/// Git cleans up when asked to end; a filter it started may take a moment longer.
const WAIT: Duration = Duration::from_secs(20);

/// Ends the git whose pid is in `pid_file` and waits until its whole group is gone. `names`: text
/// its command line has, so that another process that got the pid since is left alone. `Err` when
/// something of it is still at work.
pub(super) async fn end(pid_file: &Path, names: &str) -> Result<(), String> {
    let Some(pid) = std::fs::read_to_string(pid_file)
        .ok()
        .and_then(|s| s.trim().parse::<i32>().ok())
        .filter(|p| *p > 1)
    else {
        return Ok(());
    };
    let names = names.to_owned();
    let deadline = tokio::time::Instant::now() + WAIT;
    let mut asked = false;
    loop {
        let mark = names.clone();
        let left = tokio::task::spawn_blocking(move || look(pid, &mark))
            .await
            .unwrap_or(Left::Unknown);
        match left {
            Left::Nothing => return Ok(()),
            Left::Git if !asked => {
                tracing::info!(pid, names, "ending a git an earlier daemon left running");
                signal_group(pid, Signal::SIGTERM);
                asked = true;
            }
            _ => {}
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "a git command Captain started earlier (process group {pid}) is still at work there"
            ));
        }
        tokio::time::sleep(POLL).await;
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Left {
    Nothing,
    /// The git itself.
    Git,
    /// Something it started, or something that cannot be told apart from it: never signalled.
    Unknown,
}

fn look(pid: i32, names: &str) -> Left {
    let Ok(rows) = list_processes() else {
        return Left::Unknown;
    };
    let group: Vec<&ProcRow> = rows.iter().filter(|r| r.pgid == pid).collect();
    if group.is_empty() {
        return Left::Nothing;
    }
    if !group.iter().any(|r| r.pid == pid) {
        return Left::Unknown;
    }
    match command_line(pid) {
        Some(cmd) if cmd.contains(names) => Left::Git,
        // Ended just now, or waiting to be reaped.
        None => Left::Unknown,
        Some(cmd) if cmd == crate::supervisor::proc_tree::DEFUNCT => {
            if group.len() == 1 {
                Left::Nothing
            } else {
                Left::Unknown
            }
        }
        // The pid went to somebody else, so git's own group ended before.
        Some(_) => Left::Nothing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ends_its_own_git_and_nothing_else() {
        use std::os::unix::process::CommandExt as _;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pid");
        assert_eq!(end(&file, "x").await, Ok(()));
        let start = || {
            std::process::Command::new("sleep")
                .arg("31.4159")
                .process_group(0)
                .spawn()
                .unwrap()
        };
        let mut other = start();
        std::fs::write(&file, other.id().to_string()).unwrap();
        assert_eq!(end(&file, "/some/worktree").await, Ok(()));
        assert!(other.try_wait().unwrap().is_none());
        assert_eq!(end(&file, "31.4159").await, Ok(()));
        assert!(!other.wait().unwrap().success());
    }
}
