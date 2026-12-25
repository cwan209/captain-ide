#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Lessons from finished tasks: only the person rewords or drops one, and a dropped one is gone from
//! the log too.

use captain_core::domains::lessons::{
    KeepParams, Lesson, LessonListParams, LessonRef, NewLesson, ProposeParams, Removal,
};
use captain_core::domains::tasks::{DeleteParams, TaskCreateParams};
use captain_core::{Core, Ctx, MIGRATIONS, OpenOptions, ReadEventsParams};
use captain_protocol::ErrorCode;
use rusqlite::Connection;

fn by(actor: &str) -> Ctx {
    Ctx::new(actor, "2026-12-24T02:00:00.000Z")
}

fn noted(core: &mut Core, titles: &[&str]) -> (String, Vec<Lesson>) {
    let p = TaskCreateParams {
        title: "High chairs".into(),
        ..TaskCreateParams::default()
    };
    let task_id = core.task_create(&by("user"), &p).unwrap().result.task.id;
    let new = |t: &&str| NewLesson {
        kind: "pitfall".into(),
        title: (*t).to_owned(),
        body: "Update docs/deploy.md too.".into(),
        evidence: "deploy.md misses the waiting list".into(),
    };
    let p = ProposeParams {
        task_id: task_id.clone(),
        repo: "osteria".into(),
        read_at: "2026-12-24T02:00:00.000Z".into(),
        lessons: titles.iter().map(new).collect(),
    };
    let made = core.lesson_propose(&by("system"), &p).unwrap().result.items;
    (task_id, made)
}

fn list(core: &Core, state: Option<&str>) -> Vec<Lesson> {
    let p = LessonListParams {
        state: state.map(str::to_owned),
        repo: Some("osteria".into()),
        given_to: None,
    };
    core.lesson_list(&p).unwrap().items
}

fn keep(id: &str, body: Option<&str>) -> KeepParams {
    KeepParams {
        id: id.into(),
        title: None,
        body: body.map(str::to_owned),
    }
}

fn log(core: &Core) -> String {
    let all = core.read_events(&ReadEventsParams::default()).unwrap();
    serde_json::to_string(&all).unwrap()
}

#[test]
fn a_lesson_is_kept_until_the_person_alone_rewords_or_drops_it() {
    let mut c = Core::open_in_memory().unwrap();
    let (_, made) = noted(&mut c, &["one", "two"]);
    let id = &made[0].id;
    for actor in ["captain", "run:r_0000000000000000000000000000000a"] {
        let no = c.lesson_keep(&by(actor), &keep(id, None)).unwrap_err();
        assert_eq!(no.code(), ErrorCode::Forbidden);
        let it = LessonRef { id: id.clone() };
        let no = c.lesson_drop(&by(actor), &it).unwrap_err();
        assert_eq!(no.code(), ErrorCode::Forbidden);
    }
    c.lesson_keep(&by("user"), &keep(id, Some("Only for staff pages. ")))
        .unwrap();
    let kept = list(&c, Some("kept"));
    assert_eq!(kept.len(), 2);
    assert!(kept.iter().any(|l| l.body == "Only for staff pages."));
    assert_eq!(c.check_state().unwrap().replay, Vec::<String>::new());
}

#[test]
fn a_dropped_lesson_leaves_nothing_behind() {
    let mut c = Core::open_in_memory().unwrap();
    let (_, made) = noted(&mut c, &["one", "two"]);
    let it = LessonRef {
        id: made[0].id.clone(),
    };
    c.lesson_keep(&by("user"), &keep(&it.id, Some("private words")))
        .unwrap();
    c.lesson_drop(&by("user"), &it).unwrap();
    assert_eq!(list(&c, None).len(), 1);
    assert!(!log(&c).contains("private words"));
    assert_eq!(c.check_state().unwrap().replay, Vec::<String>::new());
}

/// Two lessons, the second noted while a lesson still waited for the person.
fn one_waits(path: &std::path::Path) -> (Core, String) {
    let mut c = Core::open(path, &OpenOptions::default()).unwrap().0;
    let (task, made) = noted(&mut c, &["one", "two"]);
    drop(c);
    let conn = Connection::open(path).unwrap();
    let id = &made[1].id;
    conn.execute("UPDATE lessons SET state = 'proposed' WHERE id = ?1", [id])
        .unwrap();
    conn.execute(
        "UPDATE events SET payload = replace(payload, '\"state\":\"kept\"', '\"state\":\"proposed\"')
         WHERE entity_id = ?1",
        [id],
    )
    .unwrap();
    drop(conn);
    let c = Core::open(path, &OpenOptions::default()).unwrap().0;
    (c, task)
}

#[test]
fn one_that_waited_still_does_and_goes_with_its_task() {
    for drop in [None, Some(true)] {
        let dir = tempfile::tempdir().unwrap();
        let (mut c, task) = one_waits(&dir.path().join("captain.db"));
        let all: Vec<String> = list(&c, None).into_iter().map(|l| l.title).collect();
        assert_eq!(all, ["two", "one"], "what waits comes first");
        assert_eq!(list(&c, Some("kept")).len(), 1);
        let p = DeleteParams {
            id: task,
            delete_branches: None,
            drop_lessons: drop,
            extra: serde_json::Map::new(),
        };
        let gone = c.task_delete(&by("user"), &p).unwrap().result;
        assert_eq!(gone.lessons, 1, "one had been kept");
        let left: Vec<String> = list(&c, None).into_iter().map(|l| l.title).collect();
        let want: &[&str] = if drop.is_some() { &[] } else { &["one"] };
        assert_eq!(left, want);
        assert_eq!(c.check_state().unwrap().replay, Vec::<String>::new());
    }
}

#[test]
fn what_finished_before_lessons_were_on_by_default_is_not_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("captain.db");
    let before = OpenOptions {
        migrations: Some(&MIGRATIONS[..27]),
        ..OpenOptions::default()
    };
    Core::open(&path, &before).unwrap().0.close().unwrap();
    let conn = Connection::open(&path).unwrap();
    // As that version wrote it: today's core names columns that came later.
    conn.execute(
        "INSERT INTO tasks (id, ord, title, brief, acceptance, phase, intent, version, created_at, updated_at)
         VALUES ('t_1', 1, 'Menu', '', '', 'approved', 'done', 1, '2026', '2026')",
        [],
    )
    .unwrap();
    drop(conn);
    let unread = |c: &Core| c.lesson_unread("9999").unwrap().len();
    assert_eq!(unread(&Core::open(&path, &before).unwrap().0), 1);
    let now = Core::open(&path, &OpenOptions::default()).unwrap().0;
    assert_eq!(unread(&now), 0);
}

#[test]
fn what_a_task_got_goes_with_the_lesson_and_with_the_task() {
    let mut c = Core::open_in_memory().unwrap();
    let (task, made) = noted(&mut c, &["one", "two"]);
    let ids: Vec<String> = made.iter().map(|l| l.id.clone()).collect();
    c.lesson_give(&by("system"), &task, &ids).unwrap();
    let given = |c: &Core| {
        let p = LessonListParams {
            given_to: Some(task.clone()),
            ..LessonListParams::default()
        };
        c.lesson_list(&p).map(|l| l.items.len())
    };
    assert_eq!(given(&c).unwrap(), 2);
    assert_eq!(c.check_state().unwrap().replay, Vec::<String>::new());
    let it = LessonRef { id: ids[0].clone() };
    c.lesson_drop(&by("user"), &it).unwrap();
    assert_eq!(given(&c).unwrap(), 1);
    let p = DeleteParams {
        id: task.clone(),
        delete_branches: None,
        drop_lessons: None,
        extra: serde_json::Map::new(),
    };
    c.task_delete(&by("user"), &p).unwrap();
    assert_eq!(given(&c).unwrap_err().code(), ErrorCode::NotFound);
    assert_eq!(list(&c, None).len(), 1, "the lesson itself stays");
}

#[test]
fn what_the_tidy_up_removed_is_listed_apart_and_comes_back_for_good() {
    let mut c = Core::open_in_memory().unwrap();
    let (_, made) = noted(&mut c, &["one", "two", "three"]);
    let mine = &made[2].id;
    c.lesson_keep(&by("user"), &keep(mine, Some("Mine")))
        .unwrap();
    let all: Vec<Removal> = [&made[0].id, mine]
        .into_iter()
        .map(|id| Removal {
            id: id.clone(),
            why: "says the same".into(),
        })
        .collect();
    let week = |c: &Core, day: u32| c.lesson_untidy(&format!("2026-12-{day}")).unwrap();
    assert!(week(&c, 24).is_empty(), "its first lesson is not that old");
    assert_eq!(week(&c, 25), ["osteria"]);
    let at = "2026-12-31T00:00:00.000Z";
    let tidy = |c: &mut Core| c.lesson_tidy(&by("system"), "osteria", at, &all);
    assert_eq!(tidy(&mut c).unwrap().result, 1, "the person's own stays");
    assert_eq!(list(&c, None).len(), 2);
    assert!(week(&c, 99).is_empty(), "nothing new since");
    let removed = list(&c, Some("removed"));
    assert_eq!(removed[0].removed_why.as_deref(), Some("says the same"));
    assert_eq!(c.check_state().unwrap().replay, Vec::<String>::new());
    c.lesson_keep(&by("user"), &keep(&removed[0].id, None))
        .unwrap();
    assert_eq!(list(&c, None).len(), 3);
    assert_eq!(tidy(&mut c).unwrap().result, 0);
    assert_eq!(c.check_state().unwrap().replay, Vec::<String>::new());
}
