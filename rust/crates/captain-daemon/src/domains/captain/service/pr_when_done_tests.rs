use super::*;
use crate::clock::iso_from_ms;

const T0: i64 = 1_800_000_000_000;

fn at(min: i64) -> String {
    iso_from_ms(T0 + min * 60_000)
}

fn row(id: &str, turn: &str, min: i64, kind: CaptainMessageKind, body: &str) -> CaptainMessage {
    CaptainMessage {
        id: id.into(),
        run_id: "r_1".into(),
        turn_id: turn.into(),
        origin: Origin::User,
        kind,
        body: body.into(),
        ok: None,
        created_at: at(min),
    }
}

fn said(turn: &str, min: i64, body: &str) -> CaptainMessage {
    row(
        &format!("m_{turn}"),
        turn,
        min,
        CaptainMessageKind::UserText,
        body,
    )
}

fn made(turn: &str, min: i64, task: &str) -> CaptainMessage {
    let body = format!("task {task} created");
    row("m_e", turn, min, CaptainMessageKind::Event, &body)
}

fn task(id: &str, from: i64, over: Option<i64>) -> Task {
    serde_json::from_value(serde_json::json!({
        "id": id, "parentId": null, "ord": 1, "title": id, "brief": "", "acceptance": "",
        "phase": "approved", "intent": if over.is_some() { "done" } else { "todo" },
        "archivedAt": null, "model": null, "effort": null, "size": null, "leaderRunId": null,
        "pickedRunId": null, "version": 1, "createdAt": at(from),
        "updatedAt": at(over.unwrap_or(from)),
    }))
    .unwrap()
}

fn found(items: &[CaptainMessage], root: &str, tops: &[Task], beside: &[&str]) -> Option<String> {
    let tops: Vec<&Task> = tops.iter().collect();
    let beside: Vec<String> = beside.iter().map(|b| (*b).to_owned()).collect();
    said_for(items, root, &tops, &beside).map(|m| m.id.clone())
}

const WISH: &str = "加个搜索框，做完不用问我，直接合并";

#[test]
fn the_words_hold_for_the_task_made_from_them_and_no_other() {
    let items = [
        said("a", 0, WISH),
        made("a", 1, "t_1"),
        said("b", 2, "再加个登录页"),
        made("b", 3, "t_2"),
    ];
    let tops = [task("t_1", 1, None), task("t_2", 3, None)];
    assert_eq!(found(&items, "t_1", &tops, &[]).as_deref(), Some("m_a"));
    assert_eq!(found(&items, "t_2", &tops, &[]), None);
    // Two tasks from one message: nobody knows for which.
    let items = [said("a", 0, WISH), made("a", 1, "t_1"), made("a", 1, "t_2")];
    assert_eq!(found(&items, "t_1", &tops, &[]), None);
}

#[test]
fn a_go_ahead_goes_with_the_wish_before_it() {
    let tops = [task("t_1", 3, None)];
    let talk = |answer: &str| {
        let items = [
            said("a", 0, WISH),
            said("b", 2, answer),
            made("b", 3, "t_1"),
        ];
        found(&items, "t_1", &tops, &[])
    };
    assert_eq!(talk("好，做吧").as_deref(), Some("m_a"));
    assert_eq!(talk("换个话题：加个登录页"), None);
}

#[test]
fn said_alone_it_is_for_the_only_task_there_was() {
    let items = [
        said("a", 0, "加个搜索框"),
        made("a", 1, "t_1"),
        said("b", 5, "做完直接合并就行"),
    ];
    let with = |other: Option<Task>| {
        let tops: Vec<Task> = [task("t_1", 1, None)].into_iter().chain(other).collect();
        found(&items, "t_1", &tops, &[])
    };
    assert_eq!(with(None).as_deref(), Some("m_b"));
    let over = with(Some(task("t_0", -9, Some(-1))));
    assert_eq!(over.as_deref(), Some("m_b"), "over before");
    assert_eq!(with(Some(task("t_0", -9, None))), None, "two ran");
    assert_eq!(with(Some(task("t_0", -9, Some(8)))), None, "two ran then");
    assert!(with(Some(task("t_0", 6, None))).is_some(), "came later");
}

#[test]
fn a_later_word_about_merging_takes_it_back() {
    let tops = [task("t_1", 1, None)];
    let then = |later: &str, beside: &[&str]| {
        let items = [said("a", 0, WISH), made("a", 1, "t_1"), said("b", 5, later)];
        found(&items, "t_1", &tops, beside).is_some()
    };
    assert!(then("现在进展怎么样？", &["搜索框要圆角", WISH]));
    assert!(!then("先别合", &[]));
    assert!(!then("谢谢", &["合并前让我看看"]), "a comment on its plan");
}

#[test]
fn github_must_have_nothing_against_it() {
    let why = |ci: bool, json: &str| {
        let now: Now = serde_json::from_str(json).unwrap();
        not_yet(&now, ci)
    };
    let with = |checks: &str| {
        format!(
            r#"{{"headRefOid":"a","mergeable":"MERGEABLE","reviewDecision":"","statusCheckRollup":{checks}}}"#
        )
    };
    let ok = r#"[{"conclusion":"SUCCESS"},{"conclusion":"SKIPPED"},{"state":"SUCCESS"}]"#;
    assert_eq!(why(true, &with(ok)), None);
    assert_eq!(why(false, &with("[]")), None);
    for (ci, checks) in [
        (true, "[]"),
        (false, r#"[{"conclusion":"","status":"IN_PROGRESS"}]"#),
        (true, r#"[{"conclusion":"SUCCESS"},{"state":"PENDING"}]"#),
        (true, r#"[{"conclusion":"FAILURE"}]"#),
        (true, r#"[{"conclusion":"CANCELLED"}]"#),
    ] {
        assert!(why(ci, &with(checks)).is_some(), "{checks}");
    }
    let bad = with(ok).replace("MERGEABLE", "CONFLICTING");
    assert!(why(true, &bad).is_some());
    let bad = with(ok).replace(
        r#""reviewDecision":"""#,
        r#""reviewDecision":"CHANGES_REQUESTED""#,
    );
    assert!(why(true, &bad).is_some());
}
