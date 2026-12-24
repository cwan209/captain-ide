use captain_core::RunRole;
use captain_core::domains::lessons::{KeepParams, NewLesson, ProposeParams};
use serde_json::json;

use super::{brief, brief_for};
use crate::testkit::{Harness, create};

/// Lessons from a finished task in the workspace, the first `keep` of them kept.
fn lessons(h: &Harness, titles: &[&str], keep: usize) {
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
    let made = h
        .store
        .command_as("system", |c, ctx| c.lesson_propose(ctx, &p))
        .unwrap();
    for l in made.items.into_iter().take(keep) {
        let p = KeepParams {
            id: l.id,
            title: None,
            body: None,
        };
        h.store
            .command_as("user", |c, ctx| c.lesson_keep(ctx, &p))
            .unwrap();
    }
}

fn on(h: &Harness) {
    std::fs::create_dir_all(&h.rt.config.home).unwrap();
    let on = r#"{"lessons":{"enabled":true}}"#;
    std::fs::write(h.rt.config.home.join("config.json"), on).unwrap();
}

#[tokio::test]
async fn only_what_was_kept_and_only_once_it_is_on() {
    let h = Harness::new(true).await;
    lessons(&h, &["Prices with A$", "Not looked at"], 1);
    let root = create(&h.store, json!({ "title": "Menu" }));
    let kid = create(&h.store, json!({ "title": "Form", "parentId": root.id }));
    let none = create(&h.store, json!({ "title": "Letter", "noRepo": true }));
    let of = |id: &str| brief_for(&h.rt, &h.store, id, RunRole::Worker).unwrap();
    assert!(!of(&root.id).contains("Lessons"), "off");
    on(&h);
    for id in [&root.id, &kid.id] {
        assert!(of(id).contains("- **Prices with A$** Body."));
        assert!(!of(id).contains("Not looked at"));
    }
    let fresh = Harness::new(true).await;
    on(&fresh);
    let id = create(&fresh.store, json!({ "title": "First" })).id;
    let first = brief(&fresh.rt, &fresh.store, &id).unwrap().brief;
    assert!(first.contains("do not write it to a memory file"));
    assert!(!first.contains("## Lessons"), "none kept yet");
    let judge = brief_for(&h.rt, &h.store, &root.id, RunRole::Verifier).unwrap();
    assert!(!judge.contains("Lessons"));
    assert!(!of(&none.id).contains("Lessons"), "no repository");
    std::fs::create_dir_all(h.ws.join("other/.git")).unwrap();
    let other = create(&h.store, json!({ "title": "Menu", "repo": "other" }));
    assert!(!of(&other.id).contains("Lessons"), "another repository");
}

#[tokio::test]
async fn of_many_the_three_nearest_to_the_task() {
    let h = Harness::new(true).await;
    on(&h);
    let titles = [
        "部署文档要一起改",
        "The booking form checks phone numbers",
        "Colours come from tokens.css",
        "Menu photos are cut square",
        "Seats are counted in the kitchen",
    ];
    lessons(&h, &titles, 5);
    let task = json!({ "title": "加部署脚本", "brief": "Also the phone field of the booking page, and the menu" });
    let id = create(&h.store, task).id;
    let got = brief(&h.rt, &h.store, &id).unwrap().brief;
    for (n, title) in titles.iter().enumerate() {
        assert_eq!(
            got.contains(title),
            [0, 1, 3].contains(&n),
            "{title}\n{got}"
        );
    }
    assert!(got.contains("(2 more: `capi lesson list --state kept --repo /"));
}
