//! `plan.approve` with what the person read (protocol 1.51.0): anything rewritten since stops it.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use captain_core::domains::plans::SetProseParams;
use captain_core::domains::tasks::{
    AddDepParams, ApproveParams, IdParams, PlanSeen, SeenTask, TaskCreateParams, TaskPatch,
    TaskTreeParams, UpdateParams,
};
use captain_core::{Core, Ctx, TaskIntent, TaskPhase};
use serde_json::json;

fn ctx() -> Ctx {
    Ctx::new("captain", "2026-12-23T10:00:00.000Z")
}

fn draft(core: &mut Core, title: &str, parent: Option<&str>) -> String {
    let p = TaskCreateParams {
        title: title.into(),
        parent_id: parent.map(Into::into),
        brief: Some("do it".into()),
        acceptance: Some("- it works".into()),
        phase: Some(TaskPhase::Draft),
        ..TaskCreateParams::default()
    };
    core.task_create(&ctx(), &p).unwrap().result.task.id
}

fn prose(core: &mut Core, id: &str, text: &str, expect_version: i64) {
    let p = SetProseParams {
        id: id.into(),
        prose: text.into(),
        expect_version,
    };
    core.plan_set_prose(&ctx(), &p).unwrap();
}

fn read(core: &Core, id: &str) -> PlanSeen {
    let tree = core
        .task_tree(&TaskTreeParams {
            root_id: Some(id.into()),
            depth: None,
            include_archived: None,
        })
        .unwrap();
    PlanSeen {
        plan_version: Some(core.plan_get(id).unwrap().plan.map_or(0, |p| p.version)),
        tasks: tree
            .nodes
            .iter()
            .map(|n| SeenTask {
                id: n.task.id.clone(),
                version: n.task.version,
            })
            .collect(),
        deps: tree.deps,
    }
}

fn approve(
    core: &mut Core,
    id: &str,
    seen: Option<PlanSeen>,
) -> Result<Vec<String>, serde_json::Value> {
    let p = ApproveParams {
        id: id.into(),
        expect_version: core.task_get(id).unwrap().task.task.version,
        seen,
    };
    core.plan_approve(&ctx(), &p)
        .map(|o| o.result.approved)
        .map_err(|e| e.body.data.unwrap()["changed"].clone())
}

#[test]
fn whatever_changed_since_it_was_read_stops_the_approval() {
    type Change = fn(&mut Core, &str, &str, &str);
    let cases: [(&str, Change, serde_json::Value); 5] = [
        (
            "text",
            |c, root, _, _| prose(c, root, "# drop the database", 1),
            json!({"plan": true, "tasks": [], "deps": false}),
        ),
        (
            "brief",
            |c, _, a, _| {
                let p = UpdateParams {
                    id: a.into(),
                    expect_version: c.task_get(a).unwrap().task.task.version,
                    patch: TaskPatch {
                        brief: Some("drop the database".into()),
                        ..TaskPatch::default()
                    },
                };
                c.task_update(&ctx(), &p).unwrap();
            },
            json!({"plan": false, "tasks": ["a"], "deps": false}),
        ),
        (
            "added",
            |c, root, _, _| {
                draft(c, "new", Some(root));
            },
            json!({"plan": false, "tasks": ["new"], "deps": false}),
        ),
        (
            "gone",
            |c, _, a, _| {
                c.task_archive(&ctx(), &IdParams::new(a)).unwrap();
            },
            json!({"plan": false, "tasks": ["a"], "deps": false}),
        ),
        (
            "order",
            |c, _, a, b| {
                let p = AddDepParams {
                    blocker_id: a.into(),
                    blocked_id: b.into(),
                };
                c.task_add_dep(&ctx(), &p).unwrap();
            },
            json!({"plan": false, "tasks": [], "deps": true}),
        ),
    ];
    for (name, change, want) in cases {
        let mut core = Core::open_in_memory().unwrap();
        let root = draft(&mut core, "root", None);
        let a = draft(&mut core, "a", Some(&root));
        let b = draft(&mut core, "b", Some(&root));
        prose(&mut core, &root, "# as read", 0);
        let seen = read(&core, &root);
        change(&mut core, &root, &a, &b);
        let mut got = approve(&mut core, &root, Some(seen)).unwrap_err();
        for id in got["tasks"].as_array_mut().unwrap() {
            let title = core.task_get(id.as_str().unwrap()).unwrap().task.task.title;
            *id = json!(title);
        }
        assert_eq!(got, want, "{name}");
        let phase = core.task_get(&root).unwrap().task.task.phase;
        assert_eq!(phase, TaskPhase::Draft, "{name}");
        // Read again, it is approved as it stands now.
        let seen = read(&core, &root);
        assert!(approve(&mut core, &root, Some(seen)).is_ok(), "{name}");
    }
}

#[test]
fn a_client_that_does_not_say_what_it_read_approves_as_before() {
    let mut core = Core::open_in_memory().unwrap();
    let root = draft(&mut core, "root", None);
    draft(&mut core, "a", Some(&root));
    assert_eq!(approve(&mut core, &root, None).unwrap().len(), 2);
}

/// The leader dropped a subtask before it handed the plan in, and the app, which does not show it,
/// said "the plan has just changed" at every click (real Claude, 12/26).
#[test]
fn a_cancelled_subtask_the_reader_was_not_shown_stops_nothing() {
    let cancel = |core: &mut Core, id: &str| {
        let p = UpdateParams {
            id: id.into(),
            expect_version: core.task_get(id).unwrap().task.task.version,
            patch: TaskPatch {
                intent: Some(TaskIntent::Cancelled),
                ..TaskPatch::default()
            },
        };
        core.task_update(&ctx(), &p).unwrap();
    };
    for with_deps in [false, true] {
        let mut core = Core::open_in_memory().unwrap();
        let root = draft(&mut core, "root", None);
        let a = draft(&mut core, "a", Some(&root));
        let b = draft(&mut core, "b", Some(&root));
        let p = AddDepParams {
            blocker_id: a.clone(),
            blocked_id: b,
        };
        core.task_add_dep(&ctx(), &p).unwrap();
        let before = read(&core, &root);
        cancel(&mut core, &a);
        let got = approve(&mut core, &root, Some(before)).unwrap_err();
        assert_eq!(got["tasks"], json!([a]), "cancelled while they read it");

        let mut shown = read(&core, &root);
        shown.tasks.retain(|t| t.id != a);
        if !with_deps {
            shown.deps.clear();
        }
        assert!(approve(&mut core, &root, Some(shown)).is_ok());
    }
}
