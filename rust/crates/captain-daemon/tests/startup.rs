// Test helpers outside #[test] fns are not covered by clippy.toml's allow-*-in-tests.
#![allow(clippy::unwrap_used, clippy::expect_used)]

//! Startup on a real database (TECH_DESIGN §7.2, §7.5): the epoch counts starts, a stop that
//! never marked a clean exit counts as a crash, and a crash loop starts the daemon in safe mode.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use captain_daemon::{Daemon, DaemonConfig, Outcome, Phase, Runtime, assemble};

fn runtime(home: &Path) -> Arc<Runtime> {
    let cfg = DaemonConfig::from_vars(
        [
            ("CAPTAIN_HOME", home.display().to_string()),
            ("CAPTAIN_TEST", "1".to_owned()),
        ]
        .map(|(k, v)| (k.to_owned(), v)),
        Path::new("/"),
    )
    .unwrap();
    Runtime::new(cfg, captain_daemon::clock::Clock::system()).unwrap()
}

/// One daemon life: bind, assemble, serve until ready, then stop (cleanly or not).
async fn life(home: &Path, clean: bool) -> (u64, Phase) {
    let rt = runtime(home);
    let bound = Daemon::bind(&rt).await.unwrap().unwrap();
    let (daemon, store) = assemble(&rt).unwrap();
    let epoch = rt.epoch();
    let serving = tokio::spawn(daemon.serve_on(bound));
    for _ in 0..3000 {
        if rt.phase() != Phase::Starting {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let phase = rt.phase();
    rt.shutdown.cancel();
    assert_eq!(serving.await.unwrap().unwrap(), Outcome::Stopped);
    if clean {
        let e = i64::try_from(epoch).unwrap();
        store
            .command_as("system", |c, ctx| c.daemon_clean_exit(ctx, e))
            .unwrap();
    }
    (epoch, phase)
}

#[tokio::test]
async fn crash_loop_starts_in_safe_mode() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    assert_eq!(life(home, true).await, (1, Phase::Ready));
    assert_eq!(life(home, true).await, (2, Phase::Ready));
    // Three unclean ends in a row: the starts after the first two are still ready.
    assert_eq!(life(home, false).await, (3, Phase::Ready));
    assert_eq!(life(home, false).await, (4, Phase::Ready));
    assert_eq!(life(home, false).await, (5, Phase::Ready));
    assert_eq!(life(home, true).await, (6, Phase::SafeMode));
    // A clean stop, even in safe mode, ends the loop.
    assert_eq!(life(home, true).await, (7, Phase::Ready));
}

#[test]
fn home_is_private() {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("captain");
    // A home left by an older build that made it 0755.
    std::fs::create_dir(&home).unwrap();
    std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o755)).unwrap();
    runtime(&home);
    for d in ["", "runs", "spool", "logs"] {
        assert_eq!(mode(&home.join(d)), 0o700, "{d}");
    }
}
