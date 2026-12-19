#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Wiki pages, artifacts and links (§5.6): write rules, search in any language, superseded pages,
//! links to deleted tasks, replay.

use captain_core::domains::tasks::{DeleteParams, TaskCreateParams};
use captain_core::domains::wiki::{
    ArtifactAddParams, ArtifactListParams, WikiCreateParams, WikiEditParams, WikiLinkParams,
    WikiListParams, WikiSupersedeParams,
};
use captain_core::{Core, Ctx};
use captain_protocol::ErrorCode;

const NOW: &str = "2026-12-19T08:00:00.000Z";

fn user() -> Ctx {
    Ctx::new("user", NOW)
}

fn agent() -> Ctx {
    Ctx::new("run:r_0000000000000000000000000000000a", NOW)
}

fn task(core: &mut Core, title: &str, parent: Option<&str>) -> String {
    let p = TaskCreateParams {
        title: title.into(),
        parent_id: parent.map(str::to_owned),
        ..TaskCreateParams::default()
    };
    core.task_create(&user(), &p).unwrap().result.task.id
}

fn page(kind: &str, title: &str, body: &str) -> WikiCreateParams {
    WikiCreateParams {
        title: title.into(),
        kind: kind.into(),
        body: body.into(),
        slug: None,
        labels: None,
        task_id: None,
    }
}

#[test]
fn slugs_are_readable_and_unique() {
    let mut c = Core::open_in_memory().unwrap();
    let a = c
        .wiki_create(&user(), &page("spec", "Cache: SQLite, not Redis!", "x"))
        .unwrap();
    let b = c
        .wiki_create(&user(), &page("spec", "Cache: SQLite, not Redis!", "y"))
        .unwrap();
    let zh = c
        .wiki_create(&user(), &page("design", "缓存 方案", "z"))
        .unwrap();
    assert_eq!(a.result.page.slug, "cache-sqlite-not-redis");
    assert_eq!(b.result.page.slug, "cache-sqlite-not-redis-2");
    assert_eq!(zh.result.page.slug, "缓存-方案");
    assert_eq!(c.wiki_get("缓存-方案").unwrap().id, zh.result.page.id);
}

#[test]
fn decisions_and_the_users_pages_are_the_users() {
    let mut c = Core::open_in_memory().unwrap();
    let e = c
        .wiki_create(&agent(), &page("decision", "Use Postgres", ""))
        .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Forbidden);
    let mine = c
        .wiki_create(&user(), &page("spec", "Spec", "v1"))
        .unwrap()
        .result
        .page;
    let edit = WikiEditParams {
        id: mine.slug.clone(),
        expect_version: 1,
        title: None,
        body: Some("hacked".into()),
        kind: None,
        labels: None,
    };
    assert_eq!(
        c.wiki_edit(&agent(), &edit).unwrap_err().code(),
        ErrorCode::Forbidden
    );
    let theirs = c
        .wiki_create(&agent(), &page("research", "Notes", "a"))
        .unwrap()
        .result
        .page;
    let sup = WikiSupersedeParams {
        id: mine.id.clone(),
        by: theirs.id.clone(),
        reason: "r".into(),
    };
    assert_eq!(
        c.wiki_supersede(&agent(), &sup).unwrap_err().code(),
        ErrorCode::Forbidden
    );
    // The person may edit anything; a stale version is a conflict.
    let ok = c.wiki_edit(&user(), &edit).unwrap().result.page;
    assert_eq!((ok.version, ok.body.as_str()), (2, "hacked"));
    assert_eq!(
        c.wiki_edit(&user(), &edit).unwrap_err().code(),
        ErrorCode::Conflict
    );
}

#[test]
fn search_finds_chinese_short_words_and_superseded_pages() {
    let mut c = Core::open_in_memory().unwrap();
    let old = c
        .wiki_create(
            &user(),
            &page("design", "缓存方案", "我们决定用数据库做缓存，不用 Redis。"),
        )
        .unwrap()
        .result
        .page;
    let new = c
        .wiki_create(
            &user(),
            &page("design", "Cache v2", "Postgres materialized views"),
        )
        .unwrap()
        .result
        .page;
    let sup = WikiSupersedeParams {
        id: old.id.clone(),
        by: new.id.clone(),
        reason: "load test".into(),
    };
    c.wiki_supersede(&user(), &sup).unwrap();
    // Three characters or more: trigram FTS, superseded included.
    let hits = c.wiki_search("数据库", None).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].page.state, "superseded");
    assert!(hits[0].snippet.contains("[数据库]"), "{}", hits[0].snippet);
    assert!(hits[0].page.body.is_empty());
    // Two characters: the scan.
    let hits = c.wiki_search("缓存", None).unwrap();
    assert_eq!(hits.len(), 1);
    assert!(hits[0].snippet.contains("缓存"));
    // Case-insensitive, and query syntax is just text.
    assert_eq!(c.wiki_search("POSTGRES", None).unwrap().len(), 1);
    assert!(c.wiki_search("\"OR NOT(", None).unwrap().is_empty());
    let shown = c.wiki_show(&new.slug).unwrap();
    assert_eq!(shown.links.len(), 1);
    assert_eq!(
        (
            shown.links[0].direction.as_str(),
            shown.links[0].role.as_str()
        ),
        ("out", "supersedes")
    );
}

#[test]
fn pages_outlive_deleted_tasks_and_artifacts_do_not() {
    let mut c = Core::open_in_memory().unwrap();
    let root = task(&mut c, "Root", None);
    let child = task(&mut c, "Child", Some(&root));
    let mut p = page("evidence", "Bench", "p99 4ms");
    p.task_id = Some(child.clone());
    let pg = c.wiki_create(&agent(), &p).unwrap().result.page;
    let link = WikiLinkParams {
        id: pg.id.clone(),
        task_id: root.clone(),
        role: None,
    };
    c.wiki_link(&user(), &link).unwrap();
    let pr = ArtifactAddParams {
        task_id: child.clone(),
        kind: "pr".into(),
        ref_: "https://github.com/o/r/pull/1".into(),
        title: None,
        state: Some("draft".into()),
    };
    c.artifact_add(&user(), &pr).unwrap();
    let tree = ArtifactListParams {
        root_id: Some(root.clone()),
        ..ArtifactListParams::default()
    };
    let kinds: Vec<String> = c
        .artifact_list(&tree)
        .unwrap()
        .into_iter()
        .map(|a| a.kind)
        .collect();
    assert_eq!(kinds, ["pr", "wiki"]);
    let by_task = WikiListParams {
        task_id: Some(root.clone()),
        ..WikiListParams::default()
    };
    assert_eq!(c.wiki_list(&by_task).unwrap().len(), 1);

    let del = DeleteParams {
        id: root.clone(),
        delete_branches: None,
        extra: serde_json::Map::new(),
    };
    c.task_delete(&user(), &del).unwrap();
    assert!(
        c.artifact_list(&ArtifactListParams::default())
            .unwrap()
            .is_empty()
    );
    let shown = c.wiki_show(&pg.id).unwrap();
    assert_eq!(shown.links.len(), 2);
    assert!(shown.links.iter().all(|l| l.deleted && l.title.is_some()));
    assert_eq!(c.wiki_list(&by_task).unwrap().len(), 1);
}

#[test]
fn replaying_the_log_rebuilds_the_wiki() {
    let mut c = Core::open_in_memory().unwrap();
    let tid = task(&mut c, "T", None);
    let mut params = page("spec", "Spec", "body one");
    params.task_id = Some(tid.clone());
    params.labels = Some(vec!["cache".into()]);
    let first = c.wiki_create(&user(), &params).unwrap().result.page;
    let second = c
        .wiki_create(&user(), &page("spec", "Spec 2", "body two"))
        .unwrap()
        .result
        .page;
    let sup = WikiSupersedeParams {
        id: first.id.clone(),
        by: second.id.clone(),
        reason: "r".into(),
    };
    c.wiki_supersede(&user(), &sup).unwrap();
    let unlink = WikiLinkParams {
        id: first.id.clone(),
        task_id: tid,
        role: Some("source".into()),
    };
    assert_eq!(c.wiki_unlink(&user(), &unlink).unwrap().result.removed, 1);
    let events = c
        .read_events(&captain_core::ReadEventsParams {
            limit: Some(1000),
            ..Default::default()
        })
        .unwrap();
    let mut fresh = Core::open_in_memory().unwrap();
    fresh.replay(&events).unwrap();
    let live = c.dump_tables().unwrap();
    let rebuilt = fresh.dump_tables().unwrap();
    for table in ["wiki_pages", "artifacts", "links"] {
        assert_eq!(live[table], rebuilt[table], "{table}");
    }
    assert_eq!(fresh.wiki_search("body", None).unwrap().len(), 2);
    let labelled = WikiListParams {
        label: Some("cache".into()),
        ..WikiListParams::default()
    };
    assert_eq!(fresh.wiki_list(&labelled).unwrap().len(), 1);
}
