use captain_core::RunRole;
use captain_core::domains::lessons::{LessonListParams, LessonRef, NewLesson, ProposeParams};
use serde_json::json;

use super::{brief, hand};
use crate::domains::lessons::LESSONS_WITHOUT_A_MODEL;
use crate::testkit::{Harness, create};

async fn home() -> Harness {
    Harness::with_vars(&LESSONS_WITHOUT_A_MODEL).await
}

/// Lessons from a finished task in the workspace.
fn lessons(h: &Harness, titles: &[&str]) {
    let from = create(&h.store, json!({ "title": "Earlier" }));
    let p = ProposeParams {
        task_id: from.id,
        repo: h.ws.canonicalize().unwrap().display().to_string(),
        read_at: h.rt.clock.now_iso(),
        lessons: titles
            .iter()
            .map(|t| NewLesson {
                kind: "fact".into(),
                title: (*t).to_owned(),
                body: "Body.".into(),
                evidence: String::new(),
            })
            .collect(),
    };
    h.store
        .command_as("system", |c, ctx| c.lesson_propose(ctx, &p))
        .unwrap();
}

fn set(h: &Harness, config: &str) {
    std::fs::create_dir_all(&h.rt.config.home).unwrap();
    std::fs::write(h.rt.config.home.join("config.json"), config).unwrap();
}

#[tokio::test]
async fn later_tasks_in_the_repository_get_them_unless_it_is_off() {
    let h = home().await;
    lessons(&h, &["Prices with A$"]);
    let root = create(&h.store, json!({ "title": "Menu" }));
    let kid = create(&h.store, json!({ "title": "Form", "parentId": root.id }));
    let none = create(&h.store, json!({ "title": "Letter", "noRepo": true }));
    let of = async |id: &str| {
        let brief = hand(&h.rt, &h.store, id, RunRole::Worker).await;
        brief.unwrap()
    };
    for off in [
        r#"{"lessons":{"enabled":false}}"#,
        r#"{"lessons":{"enable":false}}"#,
    ] {
        set(&h, off);
        assert!(!of(&root.id).await.contains("Lessons"), "{off}");
    }
    set(&h, "{}");
    for id in [&root.id, &kid.id] {
        assert!(of(id).await.contains("- **Prices with A$** Body."));
    }
    let fresh = home().await;
    let id = create(&fresh.store, json!({ "title": "First" })).id;
    let first = brief(&fresh.rt, &fresh.store, &id).unwrap().brief;
    assert!(first.contains("do not write it to a memory file"));
    assert!(!first.contains("## Lessons"), "none yet");
    let test_run = Harness::new(true).await;
    let id = create(&test_run.store, json!({ "title": "First" })).id;
    let plain = brief(&test_run.rt, &test_run.store, &id).unwrap().brief;
    assert!(!plain.contains("memory file"), "a test run did not ask");
    let judge = hand(&h.rt, &h.store, &root.id, RunRole::Verifier)
        .await
        .unwrap();
    assert!(!judge.contains("Lessons"));
    assert!(!of(&none.id).await.contains("Lessons"), "no repository");
    std::fs::create_dir_all(h.ws.join("other/.git")).unwrap();
    let other = create(&h.store, json!({ "title": "Menu", "repo": "other" }));
    assert!(
        !of(&other.id).await.contains("Lessons"),
        "another repository"
    );
}

#[tokio::test]
async fn without_a_model_the_three_nearest_by_their_words() {
    let h = home().await;
    let titles = [
        "部署文档要一起改",
        "The booking form checks phone numbers",
        "Colours come from tokens.css",
        "Menu photos are cut square",
        "Seats are counted in the kitchen",
    ];
    lessons(&h, &titles);
    let task = json!({ "title": "加部署脚本", "brief": "Also the phone field of the booking page, and the menu" });
    let id = create(&h.store, task).id;
    let got = hand(&h.rt, &h.store, &id, RunRole::Worker).await.unwrap();
    for (n, title) in titles.iter().enumerate() {
        assert_eq!(
            got.contains(title),
            [0, 1, 3].contains(&n),
            "{title}\n{got}"
        );
    }
    assert!(got.contains("(2 more: `capi lesson list --state kept --repo /"));
}

#[tokio::test]
async fn every_agent_of_a_task_gets_the_lessons_its_page_shows() {
    let h = home().await;
    let id = create(&h.store, json!({ "title": "Menu prices" })).id;
    let worker = async || {
        let brief = hand(&h.rt, &h.store, &id, RunRole::Worker).await;
        brief.unwrap()
    };
    let given = || {
        let p = LessonListParams {
            given_to: Some(id.clone()),
            ..LessonListParams::default()
        };
        h.store.query(|c| c.lesson_list(&p)).unwrap().items
    };
    worker().await;
    assert!(given().is_empty(), "there were none yet");
    lessons(&h, &["Prices with A$"]);
    brief(&h.rt, &h.store, &id).unwrap();
    assert!(given().is_empty(), "somebody only read the brief");
    worker().await;
    assert_eq!(given().len(), 1);
    lessons(&h, &["Menu prices are whole numbers"]);
    assert!(!worker().await.contains("whole numbers"));
    let it = LessonRef {
        id: given().remove(0).id,
    };
    h.store
        .command_as("user", |c, ctx| c.lesson_drop(ctx, &it))
        .unwrap();
    assert!(given().is_empty());
    assert!(worker().await.contains("whole numbers"));
}
