//! A trial's variants: which one becomes the task's worktree.

use super::*;

/// A finished trial of `n` variants as trials make them: worktrees `<task>-try-<k>` cut at
/// `base`, with their rows, so pinned git runs in them.
fn trial(f: &Fx, task: &str, base: &str, n: i64) -> (String, Vec<(String, String)>) {
    let (id, out) = started(f, task, base, n);
    end(f, &id, n);
    (id, out)
}

/// The same, still running.
fn started(f: &Fx, task: &str, base: &str, n: i64) -> (String, Vec<(String, String)>) {
    use captain_core::domains::trials::{CreateTrialParams, NewTrialVariant};
    let mut out = Vec::new();
    for k in 1..=n {
        let path = format!("{}-try-{k}", f.wt.path_for(task));
        let branch = format!("quoll/{task}-try-{k}");
        sh_git(
            f.wt.workspace(),
            &["worktree", "add", "-q", "-b", &branch, &path, base],
        );
        out.push((path, branch));
    }
    let p = CreateTrialParams {
        task_id: task.to_owned(),
        brief_snapshot: "b".into(),
        brief_hash: "h".into(),
        base_sha: base.to_owned(),
        budget_usd: 1.0,
        verifier_model: "haiku".into(),
        variants: out
            .iter()
            .map(|(path, branch)| NewTrialVariant {
                model: "haiku".into(),
                effort: None,
                branch: branch.clone(),
                worktree_path: path.clone(),
            })
            .collect(),
        id: None,
    };
    let id = f
        .store
        .command_as("user", |c, ctx| c.trial_create(ctx, &p))
        .unwrap()
        .trial
        .trial
        .id;
    (id, out)
}

fn end(f: &Fx, id: &str, n: i64) {
    use captain_core::domains::trials::{VariantEndParams, VariantRunParams};
    let elsewhere = create(&f.store, json!({"title": "runs"}));
    for k in 1..=n {
        let run =
            crate::testkit::live_run(&f.store, Some(&elsewhere.id), captain_core::RunRole::Worker);
        let rp = VariantRunParams {
            trial_id: id.to_owned(),
            variant: k,
            run_id: run.id,
        };
        f.store
            .command_as("system", |c, ctx| c.trial_variant_set_run(ctx, &rp))
            .unwrap();
        let ep = VariantEndParams {
            trial_id: id.to_owned(),
            variant: k,
            outcome: Some(captain_core::TrialOutcome::Finished),
            ..VariantEndParams::default()
        };
        f.store
            .command_as("system", |c, ctx| c.trial_variant_end(ctx, &ep))
            .unwrap();
    }
}

fn picked(f: &Fx, trial_id: &str, k: i64) {
    let p = captain_core::domains::trials::PickParams {
        trial_id: trial_id.to_owned(),
        variant: k,
        reason: "test".into(),
    };
    f.store
        .command_as("user", |c, ctx| c.trial_pick(ctx, &p))
        .unwrap();
}

#[tokio::test]
async fn picked_variant_becomes_the_tasks_worktree_and_a_repick_gives_it_back() {
    let f = fx();
    let t = create(&f.store, json!({"title": "t"}));
    let base = sh_git(f.wt.workspace(), &["rev-parse", "HEAD"]);
    let (id, v) = trial(&f, &t.id, &base, 2);
    let ((p1, b1), (p2, b2)) = (v[0].clone(), v[1].clone());
    commit_file(Path::new(&p1), "one.txt", "1\n");
    commit_file(Path::new(&p2), "two.txt", "2\n");
    std::fs::write(Path::new(&p1).join("wip.txt"), "uncommitted\n").unwrap();

    let w =
        f.wt.adopt_variant(&t.id, Path::new(&p1), &b1, &base)
            .await
            .unwrap();
    picked(&f, &id, 1);
    assert_eq!(w.path, f.wt.path_for(&t.id));
    assert_eq!(w.branch, format!("quoll/t-{}", &t.id[30..]));
    let here = Path::new(&w.path);
    assert!(here.join("one.txt").exists());
    assert!(
        here.join("wip.txt").exists(),
        "uncommitted work moves along"
    );
    assert!(!Path::new(&p1).exists());
    assert!(!f.wt.branch_exists(f.wt.workspace(), &b1).await);
    assert_eq!(sh_git(here, &["branch", "--show-current"]), w.branch);
    // Again: nothing to do.
    f.wt.adopt_variant(&t.id, Path::new(&p1), &b1, &base)
        .await
        .unwrap();

    // Dirty: a re-pick would throw the work away.
    let e = f.wt.release_to_variant(&t.id, &b1).await.unwrap_err();
    assert_eq!(e.body.code, ErrorCode::Conflict);
    sh_git(here, &["add", "."]);
    sh_git(here, &["commit", "-q", "-m", "wip"]);
    // The other variant's worktree was cleaned up at the first pick; its branch is kept.
    sh_git(f.wt.workspace(), &["worktree", "remove", "--force", &p2]);
    f.wt.release_to_variant(&t.id, &b1).await.unwrap();
    assert!(f.wt.branch_exists(f.wt.workspace(), &b1).await);
    let w =
        f.wt.adopt_variant(&t.id, Path::new(&p2), &b2, &base)
            .await
            .unwrap();
    picked(&f, &id, 2);
    let here = Path::new(&w.path);
    assert!(here.join("two.txt").exists());
    assert!(!here.join("one.txt").exists());
    let rec = f
        .store
        .query(|c| c.worktree_for_task(&t.id))
        .unwrap()
        .unwrap();
    assert!(rec.removed_at.is_none());
    assert_eq!(rec.path, w.path);
}

#[tokio::test]
async fn pick_never_replaces_the_tasks_own_work() {
    let f = fx();
    let t = create(&f.store, json!({"title": "t"}));
    let own = f.wt.ensure(&t.id).await.unwrap();
    let (_, v) = trial(&f, &t.id, &own.base_sha, 1);
    let (p1, b1) = v[0].clone();
    commit_file(Path::new(&own.path), "mine.txt", "m\n");
    let e =
        f.wt.adopt_variant(&t.id, Path::new(&p1), &b1, &own.base_sha)
            .await
            .unwrap_err();
    assert_eq!(e.body.code, ErrorCode::Conflict);
    assert!(e.body.message.contains("commit(s) of its own"));
    assert!(Path::new(&p1).exists());
    // A worktree with nothing of its own is replaced.
    let t2 = create(&f.store, json!({"title": "t2"}));
    let own2 = f.wt.ensure(&t2.id).await.unwrap();
    let (_, v) = trial(&f, &t2.id, &own2.base_sha, 1);
    let (p2, b2) = v[0].clone();
    commit_file(Path::new(&p2), "v.txt", "v\n");
    let w =
        f.wt.adopt_variant(&t2.id, Path::new(&p2), &b2, &own2.base_sha)
            .await
            .unwrap();
    assert!(Path::new(&w.path).join("v.txt").exists());
    let e =
        f.wt.adopt_variant(&t2.id, Path::new(&p2), "captain/x", &own2.base_sha)
            .await
            .unwrap_err();
    assert_eq!(e.body.code, ErrorCode::Validation);
}

#[test]
fn trial_branches() {
    assert!(is_trial_branch("captain/t_01abc-try-1"));
    assert!(is_trial_branch("quoll/t_01abc-try-1"));
    assert!(is_trial_branch("refs/heads/captain/t_01abc-try-12"));
    assert!(!is_trial_branch("captain/t_01abc"));
    assert!(!is_trial_branch("captain/t_01abc-try-"));
    assert!(!is_trial_branch("captain/t_01abc-try-x"));
    assert!(!is_trial_branch("feature/t-try-1"));
}

#[tokio::test]
async fn the_build_output_of_an_ended_evals_variants_goes_too() {
    let f = fx();
    commit_file(f.wt.workspace(), ".gitignore", "target/\n");
    let base = sh_git(f.wt.workspace(), &["rev-parse", "HEAD"]);
    let task = create(&f.store, json!({"title": "t"})).id;
    let (id, variants) = started(&f, &task, base.trim(), 2);
    let targets: Vec<_> = variants
        .iter()
        .map(|(path, _)| Path::new(path).join("target"))
        .collect();
    for t in &targets {
        std::fs::create_dir_all(t).unwrap();
        let tag = "Signature: 8a477f597d28d172789f06886806bc55";
        std::fs::write(t.join("CACHEDIR.TAG"), tag).unwrap();
    }
    assert_eq!(
        f.wt.drop_build_output(&crate::domains::git::Tidy::Finished)
            .await
            .unwrap(),
        0
    );
    end(&f, &id, 2);
    assert_eq!(
        f.wt.drop_build_output(&crate::domains::git::Tidy::Finished)
            .await
            .unwrap(),
        2
    );
    assert!(targets.iter().all(|t| !t.exists()));
}

/// A power cut left git's lock in the variant's worktree: the rename went half through, and the
/// next pick took that for all of it.
#[tokio::test]
async fn a_pick_cut_by_a_leftover_lock_ends_on_the_tasks_branch() {
    let f = fx();
    let t = create(&f.store, json!({"title": "t"}));
    let base = sh_git(f.wt.workspace(), &["rev-parse", "HEAD"]);
    let (_, v) = trial(&f, &t.id, &base, 1);
    let (p1, b1) = v[0].clone();
    commit_file(Path::new(&p1), "one.txt", "1\n");
    let git_dir = sh_git(Path::new(&p1), &["rev-parse", "--absolute-git-dir"]);
    let lock = Path::new(&git_dir).join("HEAD.lock");
    std::fs::write(&lock, "").unwrap();
    for _ in 0..2 {
        let e =
            f.wt.adopt_variant(&t.id, Path::new(&p1), &b1, &base)
                .await
                .unwrap_err();
        assert!(e.body.message.contains("HEAD.lock"), "{e:?}");
    }
    std::fs::remove_file(&lock).unwrap();
    let w =
        f.wt.adopt_variant(&t.id, Path::new(&p1), &b1, &base)
            .await
            .unwrap();
    let here = Path::new(&w.path);
    assert_eq!(sh_git(here, &["branch", "--show-current"]), w.branch);
    assert_eq!(sh_git(here, &["status", "--porcelain"]), "");
}
