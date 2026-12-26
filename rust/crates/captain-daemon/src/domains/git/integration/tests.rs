use std::path::Path;

use captain_core::domains::runs::TransitionParams;
use captain_core::{AskListParams, Confidence, RunRole, RunState};
use serde_json::json;

use super::*;
use crate::domains::git::worktrees::WorktreeDeps;
use crate::testkit::{
    FakeRuns, RunCall, commit_file, create, init_repo, live_run, runtime_at, set_intent, settle,
    store,
};

#[tokio::test]
async fn conflicting_subtask_goes_back_to_its_worker_then_to_an_ask() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    init_repo(&ws);
    let rt = runtime_at(&dir.path().join("home"));
    let st = store(&rt);
    let runs = FakeRuns::new(&st);
    rt.plug_run_control(Arc::clone(&runs) as _).unwrap();
    let wt = Worktrees::new(WorktreeDeps {
        store: Arc::clone(&st),
        workspace: ws,
        worktrees_dir: dir.path().join("home/worktrees"),
        git_env: None,
        on_removed: None,
        integration: None,
    });
    let asks = Asks::new(Arc::clone(&rt), Arc::clone(&st));
    let integ = Integration::new(Arc::clone(&rt), Arc::clone(&st), &wt, asks);
    Arc::clone(&integ).start().await.unwrap();

    let root = create(&st, json!({"title": "root"}));
    let wr = wt.ensure(&root.id).await.unwrap();
    let a = create(&st, json!({"title": "a", "parentId": root.id}));
    let wa = wt.ensure(&a.id).await.unwrap();
    let worker = live_run(&st, Some(&a.id), RunRole::Worker);
    let ended = TransitionParams {
        id: worker.id.clone(),
        to: RunState::Exited,
        confidence: Confidence::Certain,
        signal: None,
        exit_code: Some(Some(0)),
    };
    st.command_as("system", |c, ctx| c.run_transition(ctx, &ended))
        .unwrap();
    commit_file(Path::new(&wa.path), "README.md", "from a\n");
    commit_file(Path::new(&wr.path), "README.md", "from root\n");

    for round in 1..=3 {
        set_intent(&st, &a.id, TaskIntent::Done);
        // The listener spawns integrate, which spawns on_problem. Real git: slow on a busy machine.
        for _ in 0..1000 {
            settle().await;
            tokio::time::sleep(Duration::from_millis(20)).await;
            let t = st.query(|c| c.task_get(&a.id)).unwrap().task.task;
            let asked = !st
                .query(|c| c.ask_list(&AskListParams::default()))
                .unwrap()
                .items
                .is_empty();
            if t.intent == TaskIntent::Todo || asked {
                break;
            }
        }
        let t = st.query(|c| c.task_get(&a.id)).unwrap().task.task;
        let starts: Vec<_> = runs
            .calls()
            .into_iter()
            .filter_map(|c| match c {
                RunCall::Start(r) => Some(r),
                _ => None,
            })
            .collect();
        if round <= 2 {
            assert_eq!(t.intent, TaskIntent::Todo, "round {round}");
            assert_eq!(starts.len(), round);
            let last = starts.last().unwrap();
            assert!(last.brief.contains("git merge quoll/"), "{}", last.brief);
            if round == 1 {
                assert_eq!(
                    last.resume.as_ref().unwrap().from,
                    worker.id,
                    "resumes its session"
                );
            }
            // The fake's worker is live; end it so the next round can resume it.
            for r in st.query(captain_core::Core::runs_active).unwrap() {
                let p = TransitionParams {
                    id: r.run.id.clone(),
                    ..ended.clone()
                };
                st.command_as("system", |c, ctx| c.run_transition(ctx, &p))
                    .unwrap();
            }
        } else {
            assert_eq!(starts.len(), 2, "no third send-back");
            let asks = open_cards(&st);
            assert_eq!(asks.len(), 1);
            assert!(
                asks[0]
                    .body
                    .contains("already tried to resolve it 2 time(s)"),
                "{}",
                asks[0].body
            );
            assert_eq!(asks[0].route_to, "user");
        }
        if round == 3 {
            a_restart_adds_no_card_and_a_merge_closes_it(&st, &wt, &integ, &root.id, &wa.path)
                .await;
            return;
        }
        // A new commit on the child moves its head, so the next attempt is reported again.
        commit_file(Path::new(&wa.path), "a.txt", &format!("{round}\n"));
    }
}

/// Real use, 12/23: a small change to the lowest of three stacked PRs came as "pick which goes
/// first", and the leader merged the upper two into it.
#[tokio::test]
async fn a_change_below_goes_up_the_stack_and_never_down() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    init_repo(&ws);
    let url = "https://github.com/acme/app.git";
    crate::testkit::sh_git(&ws, &["remote", "add", "origin", url]);
    let rt = runtime_at(&dir.path().join("home"));
    let st = store(&rt);
    let runs = FakeRuns::new(&st);
    rt.plug_run_control(Arc::clone(&runs) as _).unwrap();
    let wt = Worktrees::new(WorktreeDeps {
        store: Arc::clone(&st),
        workspace: ws,
        worktrees_dir: dir.path().join("home/worktrees"),
        git_env: None,
        on_removed: None,
        integration: None,
    });
    // First, so that it stays: the daemon's own answer to the conflict came late once, and had
    // already reopened c.
    wt.set_on_merge_problem(Arc::new(|_| {}));
    let asks = Asks::new(Arc::clone(&rt), Arc::clone(&st));
    let integ = Integration::new(Arc::clone(&rt), Arc::clone(&st), &wt, asks);
    let root = create(&st, json!({"title": "root", "prPerSubtask": true}));
    let mut stack: Vec<Task> = Vec::new();
    for (title, text) in [
        ("a", "1\n2\n3\n"),
        ("b", "1\n2b\n3\n"),
        ("c", "1\n2b\n3c\n"),
    ] {
        let t = create(&st, json!({"title": title, "parentId": root.id}));
        if let Some(below) = stack.last() {
            let dep = captain_core::domains::tasks::AddDepParams {
                blocker_id: below.id.clone(),
                blocked_id: t.id.clone(),
            };
            st.command_as("user", |c, ctx| c.task_add_dep(ctx, &dep))
                .unwrap();
        }
        let w = wt.ensure(&t.id).await.unwrap();
        commit_file(Path::new(&w.path), "f.txt", text);
        set_intent(&st, &t.id, TaskIntent::Done);
        stack.push(t);
    }
    assert!(wt.integrate(&root.id).await.unwrap().is_empty());
    let a = wt.ensure(&stack[0].id).await.unwrap();
    commit_file(Path::new(&a.path), "f.txt", "1\n2a\n3\n");
    let p = wt.integrate(&root.id).await.unwrap().remove(0);
    assert_eq!(p.task_id, stack[0].id);
    integ.on_problem(p.clone()).await;

    let intent = |t: &Task| st.query(|c| c.task_get(&t.id)).unwrap().task.task.intent;
    assert_eq!(intent(&stack[0]), TaskIntent::Done);
    assert_eq!(intent(&stack[1]), TaskIntent::Todo);
    assert_eq!(intent(&stack[2]), TaskIntent::Done, "one at a time");
    assert!(open_cards(&st).is_empty(), "{:?}", open_cards(&st));
    let calls = runs.calls();
    let Some(RunCall::Start(run)) = calls.last() else {
        panic!("{calls:?}");
    };
    assert_eq!(run.task_id.as_ref(), Some(&stack[1].id));
    let merge = format!("git merge {}", p.branch);
    assert!(run.brief.contains(&merge), "{}", run.brief);

    // b took it in: now c follows b, not a.
    let end = TransitionParams {
        id: st.query(captain_core::Core::runs_active).unwrap()[0]
            .run
            .id
            .clone(),
        to: RunState::Exited,
        confidence: Confidence::Certain,
        signal: None,
        exit_code: Some(Some(0)),
    };
    st.command_as("system", |c, ctx| c.run_transition(ctx, &end))
        .unwrap();
    let b = wt.ensure(&stack[1].id).await.unwrap();
    crate::testkit::sh_git(
        Path::new(&b.path),
        &["merge", "-q", "-X", "theirs", "--no-edit", &p.branch],
    );
    commit_file(Path::new(&b.path), "f.txt", "1\n2ab\n3\n");
    commit_file(
        Path::new(&wt.ensure(&stack[2].id).await.unwrap().path),
        "f.txt",
        "1\n2c\n3c\n",
    );
    set_intent(&st, &stack[1].id, TaskIntent::Done);
    match integ.above(&p).await.unwrap() {
        Above::Conflicts(q) => {
            assert_eq!(q.task_id, stack[2].id);
            assert_eq!(q.into, wt.branch_of(&stack[1].id));
        }
        _ => panic!("c has not taken it in yet"),
    }
}

/// Exploratory C21 (12/23): a conflict met just after the cancel started a new worker.
#[tokio::test]
async fn a_conflict_in_a_tree_the_person_stopped_starts_nobody() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    init_repo(&ws);
    let rt = runtime_at(&dir.path().join("home"));
    let st = store(&rt);
    let runs = FakeRuns::new(&st);
    rt.plug_run_control(Arc::clone(&runs) as _).unwrap();
    let wt = Worktrees::new(WorktreeDeps {
        store: Arc::clone(&st),
        workspace: ws,
        worktrees_dir: dir.path().join("home/worktrees"),
        git_env: None,
        on_removed: None,
        integration: None,
    });
    let asks = Asks::new(Arc::clone(&rt), Arc::clone(&st));
    let integ = Integration::new(Arc::clone(&rt), Arc::clone(&st), &wt, asks);
    let root = create(&st, json!({"title": "root"}));
    let own = wt.ensure(&root.id).await.unwrap();
    let part = create(&st, json!({"title": "part", "parentId": root.id}));
    let its = wt.ensure(&part.id).await.unwrap();
    commit_file(Path::new(&its.path), "README.md", "from part\n");
    commit_file(Path::new(&own.path), "README.md", "from root\n");
    set_intent(&st, &part.id, TaskIntent::Done);
    let problem = wt.integrate(&root.id).await.unwrap().remove(0);
    let started = || {
        let calls = runs.calls();
        calls.iter().any(|c| matches!(c, RunCall::Start(_)))
    };
    for how in [TaskIntent::Cancelled, TaskIntent::Blocked] {
        set_intent(&st, &root.id, how);
        integ.on_problem(problem.clone()).await;
        let now = st.query(|c| c.task_get(&part.id)).unwrap().task.task;
        assert_eq!(now.intent, TaskIntent::Done, "{how:?}");
        assert!(!started(), "{how:?}");
        assert!(open_cards(&st).is_empty(), "{how:?}");
    }
    // Paused, not given up: it comes back once the tree goes on.
    set_intent(&st, &root.id, TaskIntent::Todo);
    integ.on_problem(problem).await;
    assert!(started());
}

fn open_cards(st: &Store) -> Vec<captain_core::Ask> {
    let p = AskListParams {
        state: Some(captain_core::AskState::Open),
        ..AskListParams::default()
    };
    st.query(|c| c.ask_list(&p)).unwrap().items
}

async fn a_restart_adds_no_card_and_a_merge_closes_it(
    st: &Arc<Store>,
    wt: &Arc<Worktrees>,
    integ: &Integration,
    root: &str,
    child: &str,
) {
    let open = || open_cards(st);
    let card = open().remove(0);
    assert!(card.is_for(AskReason::MergeConflict), "{card:?}");
    // A daemon that started since has not reported this conflict yet.
    let p = wt.integrate(root).await.unwrap().remove(0);
    integ.on_problem(p.clone()).await;
    assert_eq!(open(), std::slice::from_ref(&card));
    // Another conflict replaces it.
    let other = MergeProblem {
        conflicts: vec!["b.txt".into()],
        ..p.clone()
    };
    integ.on_problem(other).await;
    let now = open();
    assert_eq!(now.len(), 1);
    assert!(
        now[0].body.contains("conflicts in b.txt"),
        "{}",
        now[0].body
    );
    integ.integrate(root).await;
    assert_eq!(open().len(), 1, "it still conflicts");
    set_intent(st, root, TaskIntent::Done);
    integ.close_solved_by_hand(root).await.unwrap();
    assert_eq!(open().len(), 1, "finished without it");
    set_intent(st, root, TaskIntent::Todo);

    commit_file(Path::new(child), "README.md", "from root\n");
    let into = wt.integrate(root).await.unwrap();
    assert!(into.is_empty(), "{into:?}");
    integ.integrate(root).await;
    assert!(open().is_empty(), "{:?}", open());

    // Merged by the check of the task above instead, which asks nobody here.
    integ.on_problem(p).await;
    integ.close_solved_by_hand(root).await.unwrap();
    assert_eq!(open().len(), 1, "the tree goes on");
    set_intent(st, root, TaskIntent::Done);
    for _ in 0..200 {
        if open().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(open().is_empty(), "{:?}", open());
}
