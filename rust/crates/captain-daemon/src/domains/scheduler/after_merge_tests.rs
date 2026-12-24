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
    store.query(|c| stand(c, dep, now)).unwrap()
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
    let p = json!({"id": root.id, "expectVersion": root.version, "patch": {"prPerSubtask": true}});
    let p = serde_json::from_value(p).unwrap();
    store
        .command_as("user", |c, ctx| c.task_update(ctx, &p))
        .unwrap();
    let [part, beside] = ["Form", "Tests"].map(|title| {
        let kid = json!({"title": title, "phase": "approved", "parentId": root.id});
        testkit::create(&store, kid).id
    });
    merged_into_its_tree(&store, &root, &part);
    let dep = TaskDep {
        blocker_id: part.clone(),
        blocked_id: beside,
        until_merged: Some(true),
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
