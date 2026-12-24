mod keeps_work;

use captain_core::domains::trials::{
    CreateTrialParams, NewTrialVariant, VariantEndParams, VariantRunParams,
};
use captain_core::{RunRole, TrialCommands};
use serde_json::json;

use super::*;
use crate::caller::Caller;
use crate::domains::git::worktrees::WorktreeDeps;
use crate::testkit::{call, commit_file, create, init_repo, live_run, runtime_at, sh_git, store};

struct Fx {
    _dir: tempfile::TempDir,
    rt: Arc<Runtime>,
    store: Arc<Store>,
    wt: Arc<Worktrees>,
    picks: Arc<TrialPicks>,
}

fn fx() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    init_repo(&ws);
    let rt = runtime_at(&dir.path().join("home"));
    let store = store(&rt);
    let wt = Worktrees::new(WorktreeDeps {
        store: Arc::clone(&store),
        workspace: ws,
        worktrees_dir: dir.path().join("home/worktrees"),
        git_env: None,
        on_removed: None,
        integration: None,
    });
    let code = Code::new(Arc::clone(&store), Arc::clone(&wt));
    let picks = TrialPicks::new(Arc::clone(&rt), Arc::clone(&store), Arc::clone(&wt), code);
    Fx {
        _dir: dir,
        rt,
        store,
        wt,
        picks,
    }
}

/// A finished two-variant trial: variant 1 passed, variant 2 failed, each with a commit.
fn trial(f: &Fx) -> TrialFull {
    let t = create(&f.store, json!({"title": "t", "size": "M"}));
    let ws = f.wt.workspace().to_path_buf();
    let base = sh_git(&ws, &["rev-parse", "HEAD"]);
    let mut variants = Vec::new();
    for (k, model) in [(1, "opus"), (2, "sonnet")] {
        let path = format!("{}-try-{k}", f.wt.path_for(&t.id));
        let branch = format!("captain/{}-try-{k}", t.id);
        sh_git(&ws, &["worktree", "add", "-q", "-b", &branch, &path, &base]);
        commit_file(
            Path::new(&path),
            &format!("v{k}.txt"),
            &format!("{model}\n"),
        );
        variants.push(NewTrialVariant {
            model: model.into(),
            effort: Some("high".into()),
            branch,
            worktree_path: path,
        });
    }
    let p = CreateTrialParams {
        task_id: t.id.clone(),
        brief_snapshot: "do it".into(),
        brief_hash: "h".into(),
        base_sha: base,
        budget_usd: 2.0,
        verifier_model: "sonnet".into(),
        variants,
        id: None,
    };
    let id = f
        .store
        .command_as("user", |c, ctx| c.trial_create(ctx, &p))
        .unwrap()
        .trial
        .trial
        .id;
    // The variants' runs as rows only, on a task of their own: a live run on the trial's task
    // would block the pick.
    let elsewhere = create(&f.store, json!({"title": "elsewhere"}));
    for k in [1, 2] {
        let run = live_run(&f.store, Some(&elsewhere.id), RunRole::Worker);
        let rp = VariantRunParams {
            trial_id: id.clone(),
            variant: k,
            run_id: run.id,
        };
        f.store
            .command_as("system", |c, ctx| c.trial_variant_set_run(ctx, &rp))
            .unwrap();
        let ep = VariantEndParams {
            trial_id: id.clone(),
            variant: k,
            outcome: Some(TrialOutcome::Finished),
            commands: Some(TrialCommands::Pass),
            verdict: Some(if k == 1 {
                VerdictResult::Pass
            } else {
                VerdictResult::Fail
            }),
            cost_usd: Some(if k == 1 { 0.9 } else { 0.3 }),
            duration_sec: Some(60.0),
            ..VariantEndParams::default()
        };
        f.store
            .command_as("system", |c, ctx| c.trial_variant_end(ctx, &ep))
            .unwrap();
    }
    f.store.query(|c| c.trial_get(&id)).unwrap()
}

#[tokio::test]
async fn pick_diff_stats_and_the_seven_day_sweep() {
    let f = fx();
    let full = trial(&f);
    assert_eq!(full.trial.state, TrialState::Done);
    let task = full.trial.task_id.clone();
    let user = call(&f.rt, Caller::user());

    // Two variants side by side, then one against the start.
    let d = f
        .picks
        .diff(DiffIn {
            trial_id: full.trial.id.clone(),
            a: 1,
            b: Some(2),
            path: Some("v2.txt".into()),
            ..DiffIn::default()
        })
        .await
        .unwrap();
    let names: Vec<&str> = d.files.iter().map(|x| x.path.as_str()).collect();
    assert_eq!(names, ["v1.txt", "v2.txt"]);
    assert!(d.patch.unwrap().contains("+sonnet"));
    let d = f
        .picks
        .diff(DiffIn {
            trial_id: full.trial.id.clone(),
            a: 2,
            b: None,
            path: None,
            ..DiffIn::default()
        })
        .await
        .unwrap();
    assert_eq!(d.files.len(), 1);

    let st = f
        .picks
        .stats(&StatsIn {
            size: None,
            since: Some("30d".into()),
            model: None,
        })
        .unwrap();
    assert_eq!(st.groups.len(), 2);
    assert!(st.groups.iter().all(|g| g.low_sample));

    let out = f
        .picks
        .pick(
            PickIn {
                trial_id: full.trial.id.clone(),
                variant: 1,
                reason: "passed".into(),
            },
            &user,
        )
        .await
        .unwrap();
    assert_eq!(out.branch, format!("captain/t-{}", &task[30..]));
    assert_eq!(out.trial.state, TrialState::Picked);
    assert!(Path::new(&f.wt.path_for(&task)).join("v1.txt").exists());
    assert!(
        !Path::new(&full.variants[1].worktree_path).exists(),
        "unpicked worktree goes now"
    );
    let ws = f.wt.workspace().to_path_buf();
    assert!(
        f.wt.branch_exists(&ws, &full.variants[1].branch).await,
        "its branch stays 7 days"
    );
    // The picked variant is diffed where it now lives.
    let d = f
        .picks
        .diff(DiffIn {
            trial_id: full.trial.id.clone(),
            a: 1,
            b: Some(2),
            path: None,
            ..DiffIn::default()
        })
        .await
        .unwrap();
    assert_eq!(d.files.len(), 2);
    // Without a path the whole comparison comes back, as `git diff` would print it.
    let patch = d.patch.unwrap_or_default();
    assert!(
        patch.contains("-opus\ndiff --git") && patch.contains("+sonnet"),
        "{patch}"
    );

    carried_on(&f, &full);
    let out = repicked_a_failure(&f, &full, &user).await;

    assert_eq!(f.picks.sweep().await, 0);
    f.rt.clock.advance(cleanup::KEEP_UNPICKED_MS + 1000);
    assert_eq!(f.picks.sweep().await, 1);
    assert!(!f.wt.branch_exists(&ws, &full.variants[1].branch).await);
    assert!(f.wt.branch_exists(&ws, &out.branch).await);
    let gone = DiffIn {
        trial_id: full.trial.id.clone(),
        a: 2,
        b: None,
        path: None,
        ..DiffIn::default()
    };
    let e = f.picks.diff(gone).await.unwrap_err();
    assert_eq!(e.body.code, ErrorCode::NotFound);
}

/// The task carries on from the pick: variant 1 passed, so the task is done.
fn carried_on(f: &Fx, full: &TrialFull) {
    let id = &full.trial.task_id;
    let task = f.store.query(|c| c.task_get(id)).unwrap().task.task;
    assert_eq!(task.picked_run_id, full.variants[0].run_id);
    assert_eq!(task.intent, captain_core::TaskIntent::Done);
    let commits = f.store.query(|c| c.task_commits(id)).unwrap();
    assert_eq!(commits.len(), 1);
    let verdicts = f.store.query(|c| c.verdict_list(id)).unwrap();
    assert_eq!(
        verdicts.first().map(|v| v.result),
        Some(VerdictResult::Pass)
    );
}

/// Re-picking variant 2, which failed its verification, takes the pass back: the task is
/// todo again, its newest verdict is the failure, and only variant 2's commits are its own.
/// Then back to variant 1.
async fn repicked_a_failure(f: &Fx, full: &TrialFull, user: &Call) -> PickOut {
    let id = &full.trial.task_id;
    let p = PickIn {
        trial_id: full.trial.id.clone(),
        variant: 2,
        reason: "try the other".into(),
    };
    f.picks.pick(p, user).await.unwrap();
    let task = f.store.query(|c| c.task_get(id)).unwrap().task.task;
    assert_eq!(task.picked_run_id, full.variants[1].run_id);
    assert_eq!(task.intent, captain_core::TaskIntent::Todo);
    let commits = f.store.query(|c| c.task_commits(id)).unwrap();
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].run_id, full.variants[1].run_id);
    let verdicts = f.store.query(|c| c.verdict_list(id)).unwrap();
    assert_eq!(
        verdicts.first().map(|v| v.result),
        Some(VerdictResult::Fail)
    );
    let p = PickIn {
        trial_id: full.trial.id.clone(),
        variant: 1,
        reason: "back to the one that passed".into(),
    };
    f.picks.pick(p, user).await.unwrap()
}

#[tokio::test]
async fn pick_waits_for_the_trial_and_for_live_runs() {
    let f = fx();
    let full = trial(&f);
    let user = call(&f.rt, Caller::user());
    let run = live_run(&f.store, Some(&full.trial.task_id), RunRole::Worker);
    let e = f
        .picks
        .pick(
            PickIn {
                trial_id: full.trial.id.clone(),
                variant: 2,
                reason: "x".into(),
            },
            &user,
        )
        .await
        .unwrap_err();
    assert_eq!(e.body.code, ErrorCode::Conflict);
    assert!(e.body.message.contains(&run.id));
    assert!(
        Path::new(&full.variants[0].worktree_path).exists(),
        "nothing moved"
    );
}

#[test]
fn since_reads_durations_and_times() {
    let now = ms_from_iso("2026-12-19T00:00:00Z").unwrap();
    assert_eq!(since_iso("30d", now).unwrap(), "2026-11-19T00:00:00.000Z");
    assert_eq!(since_iso("1w", now).unwrap(), "2026-12-12T00:00:00.000Z");
    assert_eq!(since_iso("12h", now).unwrap(), "2026-12-18T12:00:00.000Z");
    assert_eq!(
        since_iso("2026-12-01T00:00:00Z", now).unwrap(),
        "2026-12-01T00:00:00Z"
    );
    assert!(since_iso("lately", now).is_err());
}
