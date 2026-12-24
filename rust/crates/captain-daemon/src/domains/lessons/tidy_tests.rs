use serde_json::json;

use super::*;

fn lesson(n: usize, kind: &str, body: &str) -> Entry {
    let lesson: Lesson = serde_json::from_value(json!({
        "id": format!("l_{n}"), "repo": "/w", "kind": kind, "title": format!("t{n}"), "body": body,
        "evidence": "", "state": "kept", "taskId": "t", "taskTitle": "T",
        "createdAt": format!("2026-12-{:02}T00:00:00.000Z", 10 + n), "updatedAt": "a"
    }))
    .unwrap();
    Entry {
        lesson,
        names: Vec::new(),
        gone: false,
    }
}

fn answer(all: &[Entry], said: &serde_json::Value) -> Vec<String> {
    let answer = json!({ "remove": said }).to_string();
    let got = removals(&answer, all).unwrap();
    got.into_iter().map(|r| r.id).collect()
}

#[test]
fn only_what_holds_is_removed() {
    let mut all: Vec<Entry> = (1..=6).map(|n| lesson(n, "fact", "b")).collect();
    all[2].gone = true;
    all[3].lesson.by_person = true;
    all[4].gone = true;
    all[4].lesson.kind = "rule".into();
    let of = |n: usize, why: &str, by: Option<usize>| json!({ "lesson": n, "why": why, "by": by, "say": "s" });
    let one = |v| answer(&all, &json!([v]));
    assert_eq!(one(of(1, "same", Some(2))), ["l_1"]);
    assert_eq!(one(of(1, "replaced", Some(2))), ["l_1"]);
    assert_eq!(one(of(3, "gone", None)), ["l_3"]);
    for (no, what) in [
        (of(2, "replaced", Some(1)), "by an older one"),
        (of(1, "same", None), "as nothing"),
        (of(1, "same", Some(1)), "as itself"),
        (of(1, "same", Some(9)), "as one there is not"),
        (of(1, "gone", None), "all its names are there"),
        (of(4, "same", Some(1)), "the person decided on it"),
        (of(5, "gone", None), "the person's words"),
        (of(1, "boring", None), "no reason of ours"),
    ] {
        assert!(one(no).is_empty(), "{what}");
    }
    let each_other = json!([of(1, "same", Some(2)), of(2, "same", Some(1))]);
    assert_eq!(answer(&all, &each_other), ["l_1"], "one of them stays");
    let chain = json!([of(1, "same", Some(2)), of(2, "same", Some(6))]);
    assert_eq!(answer(&all, &chain), ["l_1"], "what it leans on stays");
    assert!(removals("nothing to do", &all).is_err());
}

#[test]
fn code_is_named_in_backticks_or_as_a_path() {
    let l = lesson(
        1,
        "fact",
        "Change docs/deploy.md too, and run `npm test`. See https://x.dev/a.",
    );
    assert_eq!(names(&l.lesson), ["npm test", "docs/deploy.md"]);
}

#[test]
fn the_person_reads_titles_and_no_numbers() {
    let all: Vec<Entry> = (1..=12).map(|n| lesson(n, "fact", "b")).collect();
    let why = |say: &str| {
        let said = json!({ "remove": [{ "lesson": 1, "why": "same", "by": 12, "say": say }] });
        removals(&said.to_string(), &all).unwrap().remove(0).why
    };
    assert_eq!(why("Lesson 12 also says so."), "“t12” also says so.");
    assert_eq!(why("Said twice."), "Said twice. (→ t12)");
}
