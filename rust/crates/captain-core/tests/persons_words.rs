#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A task's own text counts as the person's words only as they wrote or approved it.

use captain_core::domains::asks::AnswerParams;
use captain_core::domains::tasks::{ApproveParams, TaskCreateParams};
use captain_core::{Core, Ctx, TaskPhase};
use serde_json::json;

fn at(actor: &str, minute: u32) -> Ctx {
    Ctx::new(actor, format!("2026-12-25T12:{minute:02}:00.000Z"))
}

fn task(core: &mut Core, who: &Ctx, brief: &str, parent: Option<&str>) -> String {
    let p = TaskCreateParams {
        title: "t".into(),
        brief: Some(brief.into()),
        acceptance: Some("a".into()),
        parent_id: parent.map(str::to_owned),
        phase: Some(TaskPhase::Draft),
        ..TaskCreateParams::default()
    };
    core.task_create(who, &p).unwrap().result.task.id
}

#[test]
fn what_an_agent_wrote_after_the_approval_is_not_theirs() {
    let mut core = Core::open_in_memory().unwrap();
    let has = |core: &Core, id: &str, word: &str| {
        core.persons_words(id)
            .unwrap()
            .iter()
            .any(|w| w.contains(word))
    };
    let root = task(&mut core, &at("captain", 0), "root words", None);
    let part = task(&mut core, &at("captain", 1), "part words", Some(&root));
    assert!(!has(&core, &part, "words"), "nobody approved it");
    let p = ApproveParams {
        id: root.clone(),
        expect_version: core.task_row(&root).unwrap().version,
        seen: None,
    };
    core.plan_approve(&at("user", 2), &p).unwrap();
    assert!(has(&core, &part, "root words") && has(&core, &part, "part words"));

    let late = task(&mut core, &at("run:r_1", 3), "late words", Some(&root));
    assert!(!has(&core, &late, "late words") && has(&core, &late, "root words"));
    assert!(!has(&core, &late, "part words"), "another part's");

    let p = serde_json::from_value(json!({
        "id": part, "expectVersion": core.task_row(&part).unwrap().version,
        "patch": {"brief": "new words"}
    }))
    .unwrap();
    core.task_update(&at("run:r_1", 4), &p).unwrap();
    assert!(!has(&core, &part, "new words") && has(&core, &part, "root words"));

    let own = task(&mut core, &at("user", 5), "own words", None);
    assert!(has(&core, &own, "own words"));
}

#[test]
fn what_they_said_last_stands_last() {
    let mut core = Core::open_in_memory().unwrap();
    let id = task(&mut core, &at("user", 0), "own words", None);
    for (minute, said) in [(1, "Leave #6 alone"), (2, "Alright, push them to #6")] {
        let p = serde_json::from_value(json!({
            "body": "?", "taskId": id, "kind": "question", "routeTo": "user"
        }))
        .unwrap();
        let ask = core.ask_create(&at("run:r_1", minute), &p).unwrap().result;
        let p = AnswerParams {
            id: ask.ask.id,
            text: said.into(),
        };
        core.ask_answer(&at("user", minute), &p).unwrap();
    }
    let words = core.persons_words(&id).unwrap();
    let said: Vec<&str> = words.iter().map(String::as_str).collect();
    assert_eq!(
        said,
        ["own words\na", "Leave #6 alone", "Alright, push them to #6"]
    );
}
