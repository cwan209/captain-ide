//! Landings of two Captains in one repository take turns too: a test install beside the daily one,
//! each with its own daemon and so its own `landing` locks. Both moved the default branch and its
//! checkout at once, and a file neither meant to leave stood staged there (12/23).

use std::fs::{File, TryLockError};
use std::path::Path;
use std::time::Duration;

/// In the repository's common git directory, which every worktree and every Captain shares.
const NAME: &str = "captain-landing.lock";
const LOOK_AGAIN: Duration = Duration::from_millis(200);
/// The repository's verify commands can run inside a turn, ten minutes by default.
const PATIENCE: Duration = Duration::from_secs(20 * 60);

/// Waits for the turn, given back when the file is dropped, also by a daemon that is killed.
/// `None`: no lock can be had here (a file system without them), and the landing goes on as it did
/// before there was one.
pub(super) async fn turn(common_dir: Option<&str>) -> Option<File> {
    let path = Path::new(common_dir?).join(NAME);
    turn_at(&path, PATIENCE).await
}

async fn turn_at(path: &Path, patience: Duration) -> Option<File> {
    let without = |why: &dyn std::fmt::Display| {
        tracing::warn!(path = %path.display(), %why, "landing without the lock between Captains");
        None
    };
    let file = match File::options().create(true).append(true).open(path) {
        Ok(f) => f,
        Err(e) => return without(&e),
    };
    let until = tokio::time::Instant::now() + patience;
    loop {
        match file.try_lock() {
            Ok(()) => return Some(file),
            Err(TryLockError::Error(e)) => return without(&e),
            Err(TryLockError::WouldBlock) if tokio::time::Instant::now() >= until => {
                return without(&"another Captain has held it too long");
            }
            Err(TryLockError::WouldBlock) => tokio::time::sleep(LOOK_AGAIN).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn one_landing_at_a_time_and_never_stuck() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join(NAME);
        let short = Duration::from_millis(50);
        let first = turn_at(&path, short).await.unwrap();
        assert!(turn_at(&path, short).await.is_none());
        let waiting = tokio::spawn({
            let path = path.clone();
            async move { turn_at(&path, Duration::from_secs(30)).await }
        });
        drop(first);
        assert!(waiting.await.unwrap().is_some());
        assert!(turn(Some("/nowhere/at/all")).await.is_none());
        assert!(turn(None).await.is_none());
    }
}
