#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A plan in parts (protocol 1.44): kept as parts, readable as prose, commentable on its words.

use captain_core::domains::comments::AddCommentParams;
use captain_core::domains::plans::{SetPartsParams, SetProseParams};
use captain_core::domains::tasks::{ApproveParams, TaskCreateParams};
use captain_core::{CommentField, Core, Ctx, TaskPhase};
use serde_json::json;

fn ctx() -> Ctx {
    Ctx::new("user", "2026-12-22T12:00:00.000Z")
}

fn task(core: &mut Core) -> String {
    let p = TaskCreateParams {
        title: "t".into(),
        ..TaskCreateParams::default()
    };
    core.task_create(&ctx(), &p).unwrap().result.task.id
}

fn parts(id: &str, version: i64) -> SetPartsParams {
    serde_json::from_value(json!({
        "id": id,
        "expectVersion": version,
        "parts": {
            "goal": "Retry what is safe",
            "decisions": [{
                "choice": "Python", "why": "quick", "alternative": "Rust",
                "snippet": {"lang": "py", "code": "if not ok:\n    return f()"}
            }]
        }
    }))
    .unwrap()
}

#[test]
fn parts_are_kept_and_their_words_can_be_commented_on() {
    let mut core = Core::open_in_memory().unwrap();
    let id = task(&mut core);
    let plan = core
        .plan_set_parts(&ctx(), &parts(&id, 0))
        .unwrap()
        .result
        .plan;
    assert_eq!(plan.version, 1);
    let view = core.plan_get(&id).unwrap();
    assert_eq!(view.plan.as_ref(), Some(&plan));
    assert_eq!(plan.parts.unwrap().decisions[0].choice, "Python");
    assert!(view.markdown.contains("## Plan\n\nRetry what is safe\n"));

    let c: AddCommentParams = serde_json::from_value(json!({
        "taskId": id, "field": CommentField::PlanProse,
        "quote": "if not ok:\n    return f()", "body": "log it too"
    }))
    .unwrap();
    let thread = core.comment_add(&ctx(), &c).unwrap().result.thread;
    assert!(thread.anchor.is_some(), "found in the code of a decision");

    assert_eq!(core.check_state().unwrap().replay, Vec::<String>::new());

    let stale = core.plan_set_parts(&ctx(), &parts(&id, 0)).unwrap_err();
    assert_eq!(stale.body.code.as_str(), "conflict");
}

#[test]
fn prose_replaces_the_parts() {
    let mut core = Core::open_in_memory().unwrap();
    let id = task(&mut core);
    core.plan_set_parts(&ctx(), &parts(&id, 0)).unwrap();
    let p = SetProseParams {
        id: id.clone(),
        prose: "by hand".into(),
        expect_version: 1,
    };
    core.plan_set_prose(&ctx(), &p).unwrap();
    let plan = core.plan_get(&id).unwrap().plan.unwrap();
    assert_eq!((plan.prose.as_str(), plan.parts), ("by hand", None));
    assert_eq!(core.check_state().unwrap().replay, Vec::<String>::new());
}

/// Real Claude, 12/24: a subtask was built and checked against a decision of its plan that neither
/// its worker nor its verifier had been told.
#[test]
fn an_approved_decision_stands_in_every_brief_below_it() {
    let mut core = Core::open_in_memory().unwrap();
    let draft = TaskCreateParams {
        title: "shipments".into(),
        acceptance: Some("a".into()),
        phase: Some(TaskPhase::Draft),
        ..TaskCreateParams::default()
    };
    let root = core.task_create(&ctx(), &draft).unwrap().result.task.id;
    let child = |core: &mut Core, parent: &str| {
        let p = TaskCreateParams {
            title: "resend".into(),
            brief: Some("Send the old status again.".into()),
            acceptance: Some("it is sent".into()),
            parent_id: Some(parent.into()),
            phase: Some(TaskPhase::Draft),
            ..TaskCreateParams::default()
        };
        core.task_create(&ctx(), &p).unwrap().result.task.id
    };
    let part = child(&mut core, &root);
    let leaf = child(&mut core, &part);
    let decided: SetPartsParams = serde_json::from_value(json!({
        "id": root, "expectVersion": 0,
        "parts": {"goal": "g", "decisions": [
            {"question": "In which order?", "choice": "The order\nthey happened in", "why": "w"},
            {"choice": "One table", "why": "w"}
        ]}
    }))
    .unwrap();
    core.plan_set_parts(&ctx(), &decided).unwrap();
    assert!(
        core.plan_decided(&leaf).unwrap().is_empty(),
        "still a draft"
    );
    assert!(!core.task_brief(&leaf).unwrap().brief.contains("## Decided"));

    let p = ApproveParams {
        id: root.clone(),
        expect_version: core.task_row(&root).unwrap().version,
        seen: None,
    };
    core.plan_approve(&ctx(), &p).unwrap();
    let lines = [
        "- In which order? → The order they happened in",
        "- One table",
    ];
    for id in [&root, &part, &leaf] {
        assert_eq!(core.plan_decided(id).unwrap(), lines);
        let brief = core.task_brief(id).unwrap().brief;
        assert!(brief.contains("## Decided with the person"), "{brief}");
        assert!(brief.contains(&lines.join("\n")), "{brief}");
    }
    let seen = core.last_seq().unwrap();
    // What its leader makes of the plan afterwards is not what the person approved.
    let write = |core: &mut Core, actor: &str, version: i64, choice: &str| {
        let p: SetPartsParams = serde_json::from_value(json!({
            "id": root, "expectVersion": version,
            "parts": {"goal": "g", "decisions": [
                {"question": "In which order?", "choice": choice, "why": "w"},
                {"choice": "One table", "why": "w"}
            ]}
        }))
        .unwrap();
        let ctx = Ctx {
            actor: actor.into(),
            ..ctx()
        };
        core.plan_set_parts(&ctx, &p).unwrap();
    };
    write(&mut core, "leader:r_1", 1, "Newest first");
    let told = core.plan_decided(&leaf).unwrap();
    assert_eq!(told[..2], lines);
    assert!(told[2].contains("counts only where the person agreed"));
    assert!(
        told[2].ends_with("In which order? → Newest first"),
        "{}",
        told[2]
    );
    // The person's own word, also through Quoll, is.
    write(&mut core, "captain", 2, "Oldest first");
    let told = core.plan_decided(&leaf).unwrap();
    assert_eq!(told, ["- In which order? → Oldest first", "- One table"]);
    let (gone, new) = core.plan_redecided(&root, seen).unwrap();
    assert_eq!((gone.len(), new.len()), (1, 1), "{gone:?} {new:?}");
}

/// What the leader made of the approved plan stays the leader's when Quoll changes one decision and
/// writes the whole plan back (exploratory TQ108, 12/25).
#[test]
fn quoll_speaks_for_the_person_only_in_what_it_changed() {
    let mut core = Core::open_in_memory().unwrap();
    let p = TaskCreateParams {
        title: "Booking".into(),
        brief: Some("b".into()),
        acceptance: Some("a".into()),
        phase: Some(TaskPhase::Draft),
        ..TaskCreateParams::default()
    };
    let root = core.task_create(&ctx(), &p).unwrap().result.task.id;
    let write = |core: &mut Core, actor: &str, version: i64, choices: [&str; 2]| {
        let decisions = choices.map(|c| json!({"choice": c, "why": "w"}));
        let p = json!({"id": root, "expectVersion": version,
            "parts": {"goal": "g", "decisions": decisions}});
        let p: SetPartsParams = serde_json::from_value(p).unwrap();
        let ctx = Ctx {
            actor: actor.into(),
            ..ctx()
        };
        core.plan_set_parts(&ctx, &p).unwrap();
    };
    write(&mut core, "leader:r_1", 0, ["Until 23:00", "One table"]);
    let p = ApproveParams {
        id: root.clone(),
        expect_version: core.task_row(&root).unwrap().version,
        seen: None,
    };
    core.plan_approve(&ctx(), &p).unwrap();
    // Counted from before the approval, what it was approved with is no change.
    let none = (Vec::new(), Vec::new());
    assert_eq!(core.plan_redecided(&root, 0).unwrap(), none);

    write(&mut core, "leader:r_1", 1, ["Until 23:00", "Two tables"]);
    assert_eq!(core.plan_redecided(&root, 0).unwrap(), none);
    write(&mut core, "captain", 2, ["Until 18:00", "Two tables"]);
    let told = core.plan_decided(&root).unwrap();
    assert_eq!(told[..2], ["- Until 18:00", "- One table"]);
    assert!(told[2].contains("Its leader wrote this") && told[2].ends_with("Two tables"));
    let line = |l: &str| vec![l.to_owned()];
    assert_eq!(
        core.plan_redecided(&root, 0).unwrap(),
        (line("- Until 23:00"), line("- Until 18:00"))
    );
}
