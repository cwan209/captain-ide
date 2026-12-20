// Test helpers outside #[test] fns are not covered by clippy.toml's allow-*-in-tests.
#![allow(clippy::unwrap_used, clippy::expect_used)]

//! #501: several runs flooding their ptys at once must not leave the daemon's headless screen
//! seconds behind the program. Each run prints a flood, records when it finished writing, then
//! prints a marker; the screen has to show the marker soon after.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use captain_adapters::{LaunchKind, LaunchPlan};
use captain_daemon::clock::Clock;
use captain_daemon::supervisor::{
    ExitInfo, StopOptions, Supervisor, SupervisorHooks, SupervisorOptions,
};
use serde_json::Value;

struct NoHooks;

impl SupervisorHooks for NoHooks {
    fn stream_line(&self, _: &str, _: Value) {}
    fn screen_changed(&self, _: &str) {}
    fn exited(&self, _: &str, _: ExitInfo) {}
}

const RUNS: usize = 4;
/// ~10 MB per run: enough that an unbounded queue leaves the screen seconds behind in a debug
/// build, small enough to finish in a few seconds once the pty is held back.
const LINES: usize = 200_000;
const MAX_LAG: Duration = Duration::from_secs(1);

fn flood_plan(done: &Path, session: &str) -> LaunchPlan {
    let mut env = BTreeMap::new();
    env.insert("PATH".to_owned(), "/usr/bin:/bin".to_owned());
    let script = format!(
        "yes 'flood line abcdefghijklmnopqrstuvwxyz 0123456789' | head -n {LINES}; \
         : > '{}'; echo FLOOD-DONE; exec sleep 60",
        done.display()
    );
    LaunchPlan {
        kind: LaunchKind::Pty,
        file: "/bin/sh".into(),
        args: vec!["-c".into(), script],
        env,
        cwd: "/".into(),
        session_ref: session.into(),
        inbox_path: None,
        idle_at_start: false,
        stdin_lines: None,
        setup_files: vec![],
        preconditions: vec![],
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn flooding_runs_keep_their_screens_current() {
    let dir = tempfile::tempdir().unwrap();
    let mut opts =
        SupervisorOptions::new(dir.path().join("runs"), Arc::new(NoHooks), Clock::system());
    opts.grace = Duration::from_millis(300);
    let sup = Supervisor::new(opts);

    let mut runs = Vec::new();
    for i in 0..RUNS {
        let id = format!("r_{i}");
        let done = dir.path().join(format!("done-{i}"));
        sup.start(&id, &flood_plan(&done, &format!("s{i}")))
            .await
            .unwrap();
        runs.push((id, done, None::<Instant>, None::<Instant>));
    }

    let deadline = Instant::now() + Duration::from_secs(120);
    while runs.iter().any(|r| r.3.is_none()) {
        assert!(Instant::now() < deadline, "floods did not finish in 120 s");
        for (id, done, printed, shown) in &mut runs {
            if printed.is_none() && done.exists() {
                *printed = Some(Instant::now());
            }
            if shown.is_none() && sup.text(id, 5).unwrap().0.contains("FLOOD-DONE") {
                let now = Instant::now();
                // The file came between the two checks: it was written just now.
                printed.get_or_insert(now);
                *shown = Some(now);
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    for (id, _, printed, shown) in &runs {
        let lag = shown.unwrap().saturating_duration_since(printed.unwrap());
        eprintln!("{id}: screen {lag:?} behind the pty");
        assert!(lag < MAX_LAG, "{id}: screen {lag:?} behind the pty");
    }
    for (id, ..) in &runs {
        sup.stop(id, StopOptions::default()).await.unwrap();
    }
}
