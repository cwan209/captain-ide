#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A repository renamed on GitHub: its PRs go on being the tasks' own (exploratory test, 12/26).

use captain_core::domains::sources::{
    AddSourceParams, AddWatchParams, ObserveParams, ObservedItem,
};
use captain_core::domains::tasks::TaskCreateParams;
use captain_core::domains::wiki::{ArtifactAddParams, ArtifactListParams};
use captain_core::{Core, Ctx, PrMoved};
use serde_json::json;

const OLD: &str = "https://github.com/o/app/pull/1";
const NEW: &str = "https://github.com/o/new-app/pull/1";

fn ctx() -> Ctx {
    Ctx::new("system", "2026-12-26T16:30:00.000Z")
}

fn link(c: &mut Core, task: &str, url: &str) {
    let p = ArtifactAddParams {
        task_id: task.into(),
        kind: "pr".into(),
        ref_: url.into(),
        title: None,
        state: None,
    };
    c.artifact_add(&ctx(), &p).unwrap();
}

fn watch(c: &mut Core, task: &str, key: &str) {
    let p = AddWatchParams {
        task_id: Some(task.into()),
        source: None,
        matcher: json!({ "itemKey": { "eq": key } })
            .as_object()
            .cloned()
            .unwrap(),
        actions: vec![json!({ "do": "wake_run" })],
        until: None,
    };
    c.watch_add(&ctx(), &p).unwrap();
}

#[test]
fn everything_that_names_a_pr_follows_the_new_name() {
    let mut c = Core::open_in_memory().unwrap();
    let p = TaskCreateParams {
        title: "Login".into(),
        ..TaskCreateParams::default()
    };
    let task = c.task_create(&ctx(), &p).unwrap().result.task.id;
    // The second of each is from a poll that took the new name for another PR.
    link(&mut c, &task, OLD);
    link(&mut c, &task, NEW);
    link(&mut c, &task, "https://github.com/o/app/pull/11");
    watch(&mut c, &task, "o/app#1");
    watch(&mut c, &task, "o/new-app#1");
    watch(&mut c, &task, "o/app#2");
    let p: AddSourceParams =
        serde_json::from_value(json!({ "name": "gh", "kind": "github-pr" })).unwrap();
    let source = c.source_add(&ctx(), &p).unwrap().result.source.id;
    let p = ObserveParams {
        source: source.clone(),
        items: vec![ObservedItem {
            key: "o/app#1".into(),
            snapshot: json!({ "state": "OPEN" }),
            version: None,
        }],
        changes: Vec::new(),
        keep: Vec::new(),
    };
    c.source_observe(&ctx(), &p).unwrap();

    let moved = |n: u8| PrMoved {
        from: format!("o/app#{n}"),
        to: format!("o/new-app#{n}"),
    };
    let p = vec![moved(1), moved(2)];
    assert_eq!(c.prs_moved(&ctx(), &p).unwrap().result, 1);
    assert_eq!(c.prs_moved(&ctx(), &p).unwrap().result, 0);

    let links = c.artifact_list(&ArtifactListParams::default()).unwrap();
    let mut links: Vec<&str> = links.iter().map(|a| a.ref_.as_str()).collect();
    links.sort_unstable();
    assert_eq!(links, ["https://github.com/o/app/pull/11", NEW]);
    let watched = c.watch_list(None).unwrap();
    let mut keys: Vec<&str> = (watched.iter())
        .map(|w| w.matcher["itemKey"]["eq"].as_str().unwrap())
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["o/new-app#1", "o/new-app#2"]);
    let items = c.source_items(&source).unwrap();
    assert_eq!(items.keys().collect::<Vec<_>>(), ["o/new-app#1"]);
    assert_eq!(c.check_state().unwrap().replay, Vec::<String>::new());
}
