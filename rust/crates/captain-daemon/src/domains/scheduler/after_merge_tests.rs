use captain_core::domains::tasks::{AddDepParams, BlockParams};
use captain_core::domains::worktrees::{MergedParams, RecordWorktreeParams};
use captain_core::{Task, TaskDep};
use serde_json::json;

use super::*;
use crate::testkit;

fn waiting() -> (std::sync::Arc<crate::store::Store>, Task, TaskDep) {
    let rt = testkit::runtime();
    let store = testkit::store(&rt);
    let [first, then] = ["Login", "Logout"]
        .map(|t| testkit::create(&store, json!({"title": t, "phase": "approved"})));
    let p = BlockParams {
        dep: AddDepParams {
            blocker_id: first.id.clone(),
            blocked_id: then.id,
        },
        until_merged: true,
    };
    let dep = store
        .command_as("user", |c, ctx| c.task_block(ctx, &p))
        .unwrap()
        .dep;
    (store, first, dep)
}

fn how(store: &crate::store::Store, dep: &TaskDep, now: i64) -> Stand {
    store
        .query(|c| stand(c, dep, &HashSet::new(), now))
        .unwrap()
}

#[tokio::test]
async fn done_without_a_repository_has_nothing_to_merge() {
    let (store, first, dep) = waiting();
    assert_eq!(how(&store, &dep, 0), Stand::Waits);
    testkit::set_intent(&store, &first.id, TaskIntent::Done);
    assert_eq!(how(&store, &dep, 0), Stand::Merged);
}

#[tokio::test]
async fn a_cancelled_task_never_merges_and_captain_reads_what_to_do() {
    let (store, first, dep) = waiting();
    testkit::set_intent(&store, &first.id, TaskIntent::Cancelled);
    let Stand::Never(why) = how(&store, &dep, 0) else {
        panic!("it goes on");
    };
    let text = store.query(|c| never(c, &dep, why)).unwrap();
    assert!(text.contains("\"Logout\"") && text.contains("but it was cancelled"));
    assert!(text.contains(&format!(
        "capi task unblock {} {}",
        first.id, dep.blocked_id
    )));
    assert_eq!(news(&json!({"payload": {"text": text}})), Some(&*text));
    assert_eq!(news(&json!({"payload": {"text": "opened a PR"}})), None);
}

#[tokio::test]
async fn a_pr_nobody_has_looked_at_yet_is_not_merged() {
    let (store, first, dep) = waiting();
    testkit::set_intent(&store, &first.id, TaskIntent::Done);
    let p = json!({"taskId": first.id, "kind": "pr", "ref": "https://github.com/acme/app/pull/1"});
    let p = serde_json::from_value(p).unwrap();
    store
        .command_as("system", |c, ctx| c.artifact_add(ctx, &p))
        .unwrap();
    assert_eq!(how(&store, &dep, 0), Stand::Waits);
    let keys = store.query(prs_waited_for).unwrap();
    assert_eq!(keys.into_iter().collect::<Vec<_>>(), ["acme/app#1"]);
}

fn merged_into_its_tree(store: &crate::store::Store, root: &Task, part: &str) {
    for id in [root.id.as_str(), part] {
        let p = RecordWorktreeParams {
            task_id: id.to_owned(),
            repo: "/r".into(),
            path: format!("/w/{id}"),
            branch: format!("captain/{id}"),
            base_sha: "a".into(),
        };
        store
            .command_as("system", |c, ctx| c.worktree_record(ctx, &p))
            .unwrap();
    }
    testkit::set_intent(store, part, TaskIntent::Done);
    let p = MergedParams {
        task_id: part.to_owned(),
        merged_sha: "b".into(),
    };
    store
        .command_as("system", |c, ctx| c.worktree_merged(ctx, &p))
        .unwrap();
}

fn one_pr_each(store: &crate::store::Store, task: &Task) {
    let p = json!({"id": task.id, "expectVersion": task.version, "patch": {"prPerSubtask": true}});
    let p = serde_json::from_value(p).unwrap();
    store
        .command_as("user", |c, ctx| c.task_update(ctx, &p))
        .unwrap();
}

/// Its branch went into the one of the task above, which said "merged" with no PR anywhere yet.
#[tokio::test]
async fn a_subtask_merged_into_its_tree_waits_for_the_trees_pr() {
    let (store, root, dep) = waiting();
    let make = |title: &str| {
        let kid = json!({"title": title, "phase": "approved", "parentId": root.id});
        testkit::create(&store, kid).id
    };
    let (part, beside) = (make("Form"), make("Tests"));
    merged_into_its_tree(&store, &root, &part);
    let after = |blocked: &str| TaskDep {
        blocker_id: part.clone(),
        blocked_id: blocked.to_owned(),
        until_merged: Some(true),
        handed_on: None,
    };
    assert_eq!(how(&store, &after(&dep.blocked_id), 0), Stand::Waits);
    assert_eq!(how(&store, &after(&beside), 0), Stand::Merged);
    testkit::set_intent(&store, &root.id, TaskIntent::Done);
    assert_eq!(how(&store, &after(&dep.blocked_id), 0), Stand::Waits);
}

/// With a PR per subtask the next one started as soon as the work was in the tree's branch, before
/// the PR it was to wait for was even open.
#[tokio::test]
async fn a_subtask_with_a_pr_of_its_own_waits_for_that_one() {
    let (store, root, _) = waiting();
    one_pr_each(&store, &root);
    let [part, beside] = ["Form", "Tests"].map(|title| {
        let kid = json!({"title": title, "phase": "approved", "parentId": root.id});
        testkit::create(&store, kid).id
    });
    merged_into_its_tree(&store, &root, &part);
    let dep = TaskDep {
        blocker_id: part.clone(),
        blocked_id: beside,
        until_merged: Some(true),
        handed_on: None,
    };
    assert_eq!(how(&store, &dep, 0), Stand::Waits);
    assert!(matches!(how(&store, &dep, i64::MAX), Stand::Never(_)));
}

#[tokio::test]
async fn what_a_cancelled_part_left_undone_never_merges() {
    let (store, _, dep) = waiting();
    let part = testkit::create(&store, json!({"title": "Part", "phase": "approved"}));
    let inside = json!({"title": "Inside", "phase": "approved", "parentId": part.id});
    let dep = TaskDep {
        blocker_id: testkit::create(&store, inside).id,
        ..dep
    };
    assert_eq!(how(&store, &dep, 0), Stand::Waits);
    testkit::set_intent(&store, &part.id, TaskIntent::Cancelled);
    assert!(matches!(how(&store, &dep, 0), Stand::Never(_)));
}

/// The PR of one subtask was merged before that of the other could be opened (GitHub was away),
/// and the next task started without the other's work (exploratory, 12/24).
#[tokio::test]
async fn a_tree_with_a_pr_per_subtask_waits_until_each_has_one() {
    let (store, root, dep) = waiting();
    let p = json!({"id": root.id, "expectVersion": root.version, "patch": {"prPerSubtask": true}});
    let p = serde_json::from_value(p).unwrap();
    store
        .command_as("user", |c, ctx| c.task_update(ctx, &p))
        .unwrap();
    let [form, tests, dropped] = ["Form", "Tests", "Extra"].map(|title| {
        let kid = json!({"title": title, "phase": "approved", "parentId": root.id});
        testkit::create(&store, kid).id
    });
    merged_into_its_tree(&store, &root, &form);
    merged_into_its_tree(&store, &root, &tests);
    testkit::set_intent(&store, &dropped, TaskIntent::Cancelled);
    testkit::set_intent(&store, &root.id, TaskIntent::Done);
    let p = json!({"taskId": form, "kind": "pr", "ref": "https://github.com/acme/app/pull/1"});
    let p = serde_json::from_value(p).unwrap();
    store
        .command_as("system", |c, ctx| c.artifact_add(ctx, &p))
        .unwrap();
    let missing = |task: &str| {
        let units = store.query(|c| without_pr(c, task)).unwrap();
        units.map(|u| u.into_iter().map(|t| t.title).collect::<Vec<_>>())
    };
    assert_eq!(missing(&root.id), Some(vec!["Tests".to_owned()]));
    assert_eq!(how(&store, &dep, 0), Stand::Waits);
    assert_eq!(
        how(&store, &dep, i64::MAX),
        Stand::Never("a subtask of it has no PR")
    );
    let log = |text: &str| {
        let p = LogParams {
            id: tests.clone(),
            kind: "note".into(),
            text: text.into(),
        };
        store
            .command_as("system", |c, ctx| c.task_log(ctx, &p))
            .unwrap();
    };
    log("GitHub did not answer, or the network was away: Quoll tries again by itself. No route");
    assert_eq!(how(&store, &dep, i64::MAX), Stand::Waits, "it comes later");
    log("Tests are written.");
    assert_eq!(missing(&root.id), Some(vec!["Tests".to_owned()]));
    // It changed nothing, so there is no PR to wait for.
    log("Nothing to open a PR for: captain/tests has no commits beyond main.");
    assert_eq!(missing(&root.id), Some(Vec::new()));
    // Work begun in a part that was cancelled gets none either.
    let part = json!({"title": "Part", "phase": "approved", "parentId": root.id});
    let part = testkit::create(&store, part);
    one_pr_each(&store, &part);
    let part = part.id;
    let left = json!({"title": "Left", "phase": "approved", "parentId": part});
    let left = testkit::create(&store, left).id;
    merged_into_its_tree(&store, &root, &left);
    testkit::set_intent(&store, &left, TaskIntent::Todo);
    assert_eq!(missing(&root.id), Some(vec!["Left".to_owned()]));
    testkit::set_intent(&store, &part, TaskIntent::Cancelled);
    assert_eq!(missing(&root.id), Some(Vec::new()));
    assert_eq!(missing(&dep.blocked_id), None);
}

#[test]
fn a_pr_merged_too_late_counts_only_when_nothing_else_tells_more() {
    let closed = || Stand::Never("its PR was closed");
    assert_eq!(together(vec![]), None);
    assert_eq!(together(vec![Stand::Late]), Some(Stand::Late));
    assert_eq!(
        together(vec![Stand::Late, Stand::Merged]),
        Some(Stand::Merged)
    );
    assert_eq!(together(vec![Stand::Late, closed()]), Some(closed()));
    let open = vec![Stand::Merged, Stand::Waits, Stand::Late];
    assert_eq!(together(open), Some(Stand::Waits));
}

#[tokio::test]
async fn work_that_is_on_the_default_branch_already_needs_no_pr() {
    let (store, first, dep) = waiting();
    let p = RecordWorktreeParams {
        task_id: first.id.clone(),
        repo: "/r".into(),
        path: format!("/w/{}", first.id),
        branch: "captain/login".into(),
        base_sha: "c".into(),
    };
    store
        .command_as("system", |c, ctx| c.worktree_record(ctx, &p))
        .unwrap();
    testkit::set_intent(&store, &first.id, TaskIntent::Done);
    assert_eq!(how(&store, &dep, 0), Stand::Waits);
    let p = LogParams {
        id: first.id.clone(),
        kind: "note".into(),
        text: "Nothing to open a PR for: captain/login has no commits beyond main.".into(),
    };
    store
        .command_as("system", |c, ctx| c.task_log(ctx, &p))
        .unwrap();
    assert_eq!(how(&store, &dep, 0), Stand::Merged);
}
