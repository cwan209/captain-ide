//! What a pick must not lose.

use super::*;

fn pick_of(full: &TrialFull, variant: i64) -> PickIn {
    PickIn {
        trial_id: full.trial.id.clone(),
        variant,
        reason: "x".into(),
    }
}

/// Exploratory P21 (12/22): the refusal came after the other variants' worktrees were deleted,
/// with what was uncommitted in them.
#[tokio::test]
async fn a_pick_refused_for_the_tasks_own_work_touches_nothing() {
    let f = fx();
    let full = trial(&f);
    let other = Path::new(&full.variants[1].worktree_path);
    std::fs::write(other.join("wip.txt"), "wip\n").unwrap();
    let own = f.wt.ensure(&full.trial.task_id).await.unwrap();
    commit_file(Path::new(&own.path), "own.txt", "own\n");
    let user = call(&f.rt, Caller::user());
    let e = f.picks.pick(pick_of(&full, 1), &user).await.unwrap_err();
    assert_eq!(e.body.code, ErrorCode::Conflict);
    assert!(
        e.body.message.contains("only compares"),
        "{}",
        e.body.message
    );
    assert!(other.join("wip.txt").exists());
    assert!(Path::new(&own.path).join("own.txt").exists());
}

#[tokio::test]
async fn uncommitted_work_of_the_others_stays_on_their_branches() {
    let f = fx();
    let full = trial(&f);
    let (other, branch) = (&full.variants[1].worktree_path, &full.variants[1].branch);
    std::fs::write(Path::new(other).join("wip.txt"), "wip\n").unwrap();
    let user = call(&f.rt, Caller::user());
    f.picks.pick(pick_of(&full, 1), &user).await.unwrap();
    assert!(!Path::new(other).exists());
    let show = ["show", &format!("{branch}:wip.txt")];
    assert_eq!(sh_git(f.wt.workspace(), &show), "wip");
    assert!(f.wt.branch_exists(f.wt.workspace(), branch).await);
}
