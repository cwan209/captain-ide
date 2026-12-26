use captain_core::domains::runs::TransitionParams;
use captain_core::domains::tasks::AddDepParams;
use captain_core::{Confidence, RunRole, RunState};
use serde_json::json;

use super::*;
use crate::domains::asks::Asks;
use crate::domains::git::worktrees::tests::{Fx, fx};
use crate::testkit::{FakeRuns, RunCall, commit_file, create, live_run, sh_git};

struct Site {
    f: Fx,
    integ: Arc<Integration>,
    runs: Arc<FakeRuns>,
    root: String,
    then: String,
    /// Where the worker of `first` works.
    at: String,
}

/// `then` waits for `first`, which a worker is on.
async fn site() -> Site {
    let f = fx();
    let runs = FakeRuns::new(&f.store);
    f.rt.plug_run_control(Arc::clone(&runs) as _).unwrap();
    let asks = Asks::new(Arc::clone(&f.rt), Arc::clone(&f.store));
    let integ = Integration::new(Arc::clone(&f.rt), Arc::clone(&f.store), &f.wt, asks);
    let root = create(&f.store, json!({"title": "site", "phase": "approved"})).id;
    let sub = |title: &str| {
        let task = json!({"title": title, "parentId": root, "phase": "approved"});
        create(&f.store, task).id
    };
    let (first, then) = (sub("first"), sub("then"));
    let dep = AddDepParams {
        blocker_id: first.clone(),
        blocked_id: then.clone(),
    };
    f.store
        .command_as("user", |c, ctx| c.task_add_dep(ctx, &dep))
        .unwrap();
    let at = f.wt.ensure(&first).await.unwrap().path;
    let run = live_run(&f.store, Some(&first), RunRole::Worker);
    let p = TransitionParams {
        id: run.id,
        to: RunState::Working,
        confidence: Confidence::Certain,
        signal: None,
        exit_code: None,
    };
    f.store
        .command_as("system", |c, ctx| c.run_transition(ctx, &p))
        .unwrap();
    Site {
        f,
        integ,
        runs,
        root,
        then,
        at,
    }
}

impl Site {
    fn started(&self) -> bool {
        let got = self.f.store.query(|c| c.task_get(&self.then)).unwrap();
        got.task.ready
    }

    fn told(&self) -> Vec<String> {
        let sent = |c: RunCall| match c {
            RunCall::Send(_, text) => Some(text),
            _ => None,
        };
        self.runs.calls().into_iter().filter_map(sent).collect()
    }
}

#[tokio::test]
async fn the_first_commit_lets_the_next_one_start() {
    let s = site().await;
    let mut seen = Seen::default();
    let empty = ["commit", "-q", "--allow-empty", "-m", "begin"];
    sh_git(Path::new(&s.at), &empty);
    s.integ.look(&mut seen).await;
    assert!(!s.started());
    commit_file(Path::new(&s.at), "first.txt", "1");
    s.integ.look(&mut seen).await;
    assert!(s.started());
    let its = s.f.wt.ensure(&s.then).await.unwrap().path;
    assert!(Path::new(&its).join("first.txt").exists());
    assert_eq!(s.told(), Vec::<String>::new());
}

/// Generated files that were not committed made the next one's start useless (12/26).
#[tokio::test]
async fn a_file_left_beside_the_commit_is_given_time_to_follow() {
    let s = site().await;
    let mut seen = Seen::default();
    commit_file(Path::new(&s.at), "first.txt", "1");
    std::fs::write(Path::new(&s.at).join("left.txt"), "2").unwrap();
    let made = sh_git(Path::new(&s.at), &["log", "-1", "--format=%ct"]);
    let made = made.trim().parse::<i64>().unwrap() * 1000;
    s.f.rt.clock.advance(made - s.f.rt.clock.now_ms() + 1000);
    s.integ.look(&mut seen).await;
    assert!(!s.started());
    s.f.rt.clock.advance(SETTLED_MS);
    s.integ.look(&mut seen).await;
    assert!(s.started());
    let its = s.f.wt.ensure(&s.then).await.unwrap().path;
    assert!(!Path::new(&its).join("left.txt").exists());
    assert!(Path::new(&s.at).join("left.txt").exists());
}

#[tokio::test]
async fn a_worker_that_commits_nothing_is_asked_once() {
    let s = site().await;
    let mut seen = Seen::default();
    s.integ.look(&mut seen).await;
    assert_eq!(s.told(), Vec::<String>::new());
    s.f.rt.clock.advance(URGE_AFTER_MS);
    s.integ.look(&mut seen).await;
    s.integ.look(&mut seen).await;
    let told = s.told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("holds up \"then\""), "{told:?}");
}

#[tokio::test]
async fn a_conflict_is_told_once_for_each_commit() {
    let s = site().await;
    let mut seen = Seen::default();
    let above = s.f.wt.ensure(&s.root).await.unwrap().path;
    commit_file(Path::new(&above), "README.md", "from another\n");
    commit_file(Path::new(&s.at), "README.md", "from first\n");
    s.integ.look(&mut seen).await;
    s.integ.look(&mut seen).await;
    assert!(!s.started());
    let told = s.told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("README.md") && told[0].contains("git merge"));
}
