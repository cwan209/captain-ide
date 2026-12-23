//! One daemon per home, from before it touches the database until its process ends: a lock on
//! `<home>/captaind.lock`. The socket alone did not hold that (12/23): a daemon answers on it only
//! once it serves, so one still upgrading a large database lost it to the next one after a second,
//! and both wrote to the database; and one that was stopping deleted its successor's socket.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::time::{Duration, Instant};

use captain_protocol::{CaptainError, ErrorCode};

use super::socket::probe_daemon;

pub const NAME: &str = "captaind.lock";
/// How long a daemon that does not answer gets: to stop its agents, or to upgrade the database.
pub const PATIENCE: Duration = Duration::from_secs(60);
const EVERY: Duration = Duration::from_millis(100);
const PROBE: Duration = Duration::from_secs(1);

/// Held until dropped or the process ends. Agents do not inherit it.
#[derive(Debug)]
pub struct HomeLock(#[allow(dead_code)] Option<File>);

#[derive(Debug)]
pub enum Taken {
    Ours(HomeLock),
    /// Another daemon has this home, and answers.
    AnotherDaemon,
}

/// Takes the lock, waiting up to `patience` for a daemon that holds it without answering.
pub async fn take(home: &Path, socket: &Path, patience: Duration) -> Result<Taken, CaptainError> {
    let path = home.join(NAME);
    // Without a lock (a file system that has none) the socket still keeps most daemons apart.
    let unlocked = |e: &std::io::Error| {
        tracing::warn!(error = %e, path = %path.display(), "could not lock the home");
        Ok(Taken::Ours(HomeLock(None)))
    };
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(&path);
    let mut file = match file {
        Ok(f) => f,
        Err(e) => return unlocked(&e),
    };
    let started = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => {
                // Only for the message below.
                let _ = file
                    .set_len(0)
                    .and_then(|()| write!(file, "{}", std::process::id()));
                return Ok(Taken::Ours(HomeLock(Some(file))));
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(e)) => return unlocked(&e),
        }
        if probe_daemon(socket, PROBE).await {
            return Ok(Taken::AnotherDaemon);
        }
        if started.elapsed() >= patience {
            let pid = std::fs::read_to_string(&path).unwrap_or_default();
            return Err(CaptainError::new(
                ErrorCode::DaemonUnavailable,
                format!("another Captain daemon (pid {pid}) is running but does not answer"),
            )
            .with_hint(format!(
                "it may still be upgrading a large database: wait and try again; if it hangs, end it with `kill -9 {pid}`, then `capi daemon start`"
            )));
        }
        tokio::time::sleep(EVERY).await;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;

    const SHORT: Duration = Duration::from_millis(300);

    #[tokio::test]
    async fn the_second_waits_for_the_first_to_go() {
        let dir = tempfile::tempdir().unwrap();
        let (home, sock) = (dir.path().to_owned(), dir.path().join("s"));
        let Taken::Ours(first) = take(&home, &sock, SHORT).await.unwrap() else {
            panic!("the home is free");
        };
        let e = take(&home, &sock, SHORT).await.unwrap_err();
        let pid = std::process::id().to_string();
        assert!(e.body.message.contains(&pid), "{}", e.body.message);

        let second = tokio::spawn(async move { take(&home, &sock, PATIENCE).await });
        tokio::time::sleep(SHORT).await;
        assert!(!second.is_finished());
        drop(first);
        assert!(matches!(second.await.unwrap().unwrap(), Taken::Ours(_)));
    }
}
