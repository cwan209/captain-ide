#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Work added under a done task reopens it, as reopening a subtask does (#254): a ✅ task holding
//! a running subtask looked finished while its tree still ran (live-tree black-box, 12/21).

use captain_core::domains::tasks::{
    ApproveParams, IdParams, MoveParams, TaskCreateParams, TaskPatch, UpdateParams,
};
use captain_core::{Core, Ctx, TaskIntent, TaskPhase};

fn ctx() -> Ctx {
    Ctx::new("user", "2026-12-21T02:00:00.000Z")
}

fn create(core: &mut Core, title: &str, parent: Option<&str>) -> String {
    let p = TaskCreateParams {
        title: title.into(),
        parent_id: parent.map(str::to_owned),
        ..TaskCreateParams::default()
    };
    core.task_create(&ctx(), &p).unwrap().result.task.id
}

fn set_intent(core: &mut Core, id: &str, intent: TaskIntent) {
    let v = core.task_get(id).unwrap().task.task.version;
    let p = UpdateParams {
        id: id.into(),
        expect_version: v,
        patch: TaskPatch {
            intent: Some(intent),
            ..TaskPatch::default()
        },
    };
    core.task_update(&ctx(), &p).unwrap();
}

fn intent(core: &Core, id: &str) -> TaskIntent {
    core.task_get(id).unwrap().task.task.intent
}

#[test]
fn a_subtask_added_under_done_work_reopens_it() {
    let mut core = Core::open_in_memory().unwrap();
    let root = create(&mut core, "root", None);
    let a = create(&mut core, "a", Some(&root));
    set_intent(&mut core, &a, TaskIntent::Done);
    set_intent(&mut core, &root, TaskIntent::Done);

    create(&mut core, "a1", Some(&a));
    assert_eq!(intent(&core, &a), TaskIntent::Todo);
    assert_eq!(intent(&core, &root), TaskIntent::Todo);
}

#[test]
fn a_draft_under_done_work_leaves_it_done() {
    let mut core = Core::open_in_memory().unwrap();
    let root = create(&mut core, "root", None);
    set_intent(&mut core, &root, TaskIntent::Done);
    let p = TaskCreateParams {
        title: "idea".into(),
        parent_id: Some(root.clone()),
        phase: Some(TaskPhase::Draft),
        ..TaskCreateParams::default()
    };
    core.task_create(&ctx(), &p).unwrap();
    assert_eq!(intent(&core, &root), TaskIntent::Done);
}

#[test]
fn open_work_moved_under_done_work_reopens_it_finished_work_does_not() {
    let mut core = Core::open_in_memory().unwrap();
    let done = create(&mut core, "done", None);
    set_intent(&mut core, &done, TaskIntent::Done);
    let other = create(&mut core, "other", None);
    let finished = create(&mut core, "finished", Some(&other));
    let open = create(&mut core, "open", Some(&other));
    set_intent(&mut core, &finished, TaskIntent::Done);

    let mv = |core: &mut Core, id: &str| {
        let v = core.task_get(id).unwrap().task.task.version;
        let p = MoveParams {
            id: id.into(),
            expect_version: v,
            new_parent_id: Some(done.clone()),
            before: None,
        };
        core.task_move(&ctx(), &p).unwrap();
    };
    mv(&mut core, &finished);
    assert_eq!(intent(&core, &done), TaskIntent::Done);
    core.task_archive(&ctx(), &IdParams::new(&open)).unwrap();
    mv(&mut core, &open);
    assert_eq!(intent(&core, &done), TaskIntent::Done, "archived: no work");
    core.task_unarchive(&ctx(), &IdParams::new(&open)).unwrap();
    assert_eq!(intent(&core, &done), TaskIntent::Todo);

    set_intent(&mut core, &done, TaskIntent::Done);
    let more = create(&mut core, "more", Some(&other));
    mv(&mut core, &more);
    assert_eq!(intent(&core, &done), TaskIntent::Todo);
}

fn draft(core: &mut Core, title: &str, parent: &str) -> String {
    let p = TaskCreateParams {
        title: title.into(),
        brief: Some("b".into()),
        acceptance: Some("a".into()),
        parent_id: Some(parent.into()),
        phase: Some(TaskPhase::Draft),
        ..TaskCreateParams::default()
    };
    core.task_create(&ctx(), &p).unwrap().result.task.id
}

/// Exploratory X1, 12/22: the check passed, the task landed, and the subtask added meanwhile
/// stayed on its branch.
#[test]
fn a_subtask_added_under_work_being_verified_sends_it_back_to_todo() {
    let mut core = Core::open_in_memory().unwrap();
    let root = create(&mut core, "root", None);
    set_intent(&mut core, &root, TaskIntent::Verify);
    let idea = draft(&mut core, "idea", &root);
    assert_eq!(intent(&core, &root), TaskIntent::Verify, "a draft can wait");
    assert!(!core.open_work_under(&root).unwrap());
    set_intent(&mut core, &idea, TaskIntent::Cancelled);

    create(&mut core, "a", Some(&root));
    assert_eq!(intent(&core, &root), TaskIntent::Todo);
    assert!(core.open_work_under(&root).unwrap());
}

/// A leader adds subtasks as drafts: they become work only when approved.
#[test]
fn approving_drafts_reopens_what_is_above_them() {
    for was in [TaskIntent::Done, TaskIntent::Verify] {
        for whole_tree in [true, false] {
            let mut core = Core::open_in_memory().unwrap();
            let root = create(&mut core, "root", None);
            set_intent(&mut core, &root, was);
            let a = draft(&mut core, "a", &root);
            let id = if whole_tree { root.clone() } else { a };
            let p = ApproveParams {
                expect_version: core.task_get(&id).unwrap().task.task.version,
                id: id.clone(),
                seen: None,
            };
            let out = core.plan_approve(&ctx(), &p).unwrap().result;
            assert_eq!(intent(&core, &root), TaskIntent::Todo);
            assert_eq!(out.task, core.task_get(&id).unwrap().task.task);
        }
    }
}

#[test]
fn open_work_back_from_the_archive_reopens_what_is_above_it() {
    let mut core = Core::open_in_memory().unwrap();
    let root = create(&mut core, "root", None);
    let a = create(&mut core, "a", Some(&root));
    core.task_archive(&ctx(), &IdParams::new(&a)).unwrap();
    set_intent(&mut core, &root, TaskIntent::Done);
    core.task_unarchive(&ctx(), &IdParams::new(&a)).unwrap();
    assert_eq!(intent(&core, &root), TaskIntent::Todo);
}

/// It started its agents again, though nobody had asked for more than to see it.
#[test]
fn a_done_tree_back_from_the_archive_stays_done() {
    let mut core = Core::open_in_memory().unwrap();
    let root = create(&mut core, "root", None);
    let a = create(&mut core, "a", Some(&root));
    set_intent(&mut core, &root, TaskIntent::Done);
    core.task_archive(&ctx(), &IdParams::new(&root)).unwrap();
    core.task_unarchive(&ctx(), &IdParams::new(&root)).unwrap();
    assert_eq!(intent(&core, &root), TaskIntent::Done);
    assert_eq!(intent(&core, &a), TaskIntent::Todo);
}

/// Exploratory C24, 12/23: a draft that the person started by hand was merged into the done task's
/// branch, and its PR never got that work. One ticked off without a worker brings nothing.
#[test]
fn a_draft_worked_on_and_finished_under_done_work_reopens_it() {
    for (worked, want) in [(true, TaskIntent::Todo), (false, TaskIntent::Done)] {
        let mut core = Core::open_in_memory().unwrap();
        let root = create(&mut core, "root", None);
        let idea = draft(&mut core, "idea", &root);
        set_intent(&mut core, &root, TaskIntent::Done);
        if worked {
            let run = serde_json::from_value(serde_json::json!({
                "taskId": idea, "role": "worker", "adapter": "fake", "model": "haiku",
                "cwd": "/tmp", "runToken": "t".repeat(36), "logPath": "/tmp/x.log",
            }));
            core.run_create(&ctx(), &run.unwrap()).unwrap();
        }
        set_intent(&mut core, &idea, TaskIntent::Verify);
        assert_eq!(intent(&core, &root), TaskIntent::Done);
        set_intent(&mut core, &idea, TaskIntent::Done);
        assert_eq!(intent(&core, &root), want);
        assert!(core.news_since_last_status(&root).unwrap());
    }
}

/// Exploratory C28, 12/24: a tree cancelled in the middle of its check and taken up again was never
/// checked. One that was done when it was cancelled waits for the person to say what is missing.
#[test]
fn taking_back_a_cancel_goes_on_where_the_tree_was() {
    for (was, news) in [
        (TaskIntent::Verify, true),
        (TaskIntent::Todo, true),
        (TaskIntent::Done, false),
    ] {
        let mut core = Core::open_in_memory().unwrap();
        let root = create(&mut core, "root", None);
        let a = create(&mut core, "a", Some(&root));
        set_intent(&mut core, &a, TaskIntent::Done);
        if was != TaskIntent::Todo {
            set_intent(&mut core, &root, was);
        }
        set_intent(&mut core, &root, TaskIntent::Cancelled);
        assert!(!core.news_since_last_status(&root).unwrap());
        set_intent(&mut core, &root, TaskIntent::Todo);
        assert_eq!(core.news_since_last_status(&root).unwrap(), news, "{was:?}");
    }
}

/// Its leader added "merge main" just before the check passed and took it back a moment later: the
/// task stood in todo, and a card asked the person to have it checked (real Claude, 12/26).
#[test]
fn cancelling_the_subtask_that_opened_a_done_task_again_leads_to_its_check() {
    let mut core = Core::open_in_memory().unwrap();
    let root = create(&mut core, "root", None);
    let a = create(&mut core, "a", Some(&root));
    set_intent(&mut core, &a, TaskIntent::Done);
    set_intent(&mut core, &root, TaskIntent::Done);
    let more = create(&mut core, "merge main", Some(&root));
    assert_eq!(intent(&core, &root), TaskIntent::Todo);
    assert!(!core.news_since_last_status(&root).unwrap());
    set_intent(&mut core, &more, TaskIntent::Cancelled);
    assert!(core.news_since_last_status(&root).unwrap());
    // A check that failed is not started again for that.
    set_intent(&mut core, &root, TaskIntent::Verify);
    set_intent(&mut core, &root, TaskIntent::Todo);
    let other = create(&mut core, "other", Some(&root));
    set_intent(&mut core, &other, TaskIntent::Cancelled);
    assert!(!core.news_since_last_status(&root).unwrap());
}
