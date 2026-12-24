#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Lessons from finished tasks: only the person keeps or drops one, and a dropped one is gone from
//! the log too.

use captain_core::domains::lessons::{
    KeepParams, Lesson, LessonListParams, LessonRef, NewLesson, ProposeParams,
};
use captain_core::domains::tasks::{DeleteParams, TaskCreateParams};
use captain_core::{Core, Ctx, ReadEventsParams};
use captain_protocol::ErrorCode;

fn by(actor: &str) -> Ctx {
    Ctx::new(actor, "2026-12-24T02:00:00.000Z")
}

fn proposed(core: &mut Core, titles: &[&str]) -> (String, Vec<Lesson>) {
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
fn the_person_alone_decides_and_in_their_own_words() {
    let mut c = Core::open_in_memory().unwrap();
    let (_, made) = proposed(&mut c, &["one", "two"]);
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
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].body, "Only for staff pages.");
    let all: Vec<String> = list(&c, None).into_iter().map(|l| l.title).collect();
    assert_eq!(all, ["two", "one"], "what waits for the person comes first");
    assert_eq!(c.check_state().unwrap().replay, Vec::<String>::new());
}

#[test]
fn a_dropped_lesson_leaves_nothing_behind() {
    let mut c = Core::open_in_memory().unwrap();
    let (_, made) = proposed(&mut c, &["one", "two"]);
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

#[test]
fn deleting_a_task_takes_what_was_not_kept_and_the_rest_when_asked() {
    for drop in [None, Some(true)] {
        let mut c = Core::open_in_memory().unwrap();
        let (task, made) = proposed(&mut c, &["one", "two"]);
        c.lesson_keep(&by("user"), &keep(&made[0].id, None))
            .unwrap();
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
