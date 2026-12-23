use serde_json::json;

use super::*;

const NOW: &str = "2026-12-22T10:05:00.000Z";

fn item(n: u32, status: &Value, doing: &Value) -> Value {
    json!({"taskId": format!("t_{n}"), "url": format!("https://github.com/acme/shop/pull/{n}"),
        "key": format!("acme/shop#{n}"), "title": format!("PR {n}"), "status": status,
        "polledAt": "2026-12-22T10:02:00.000Z", "sourceState": "ok", "sourceError": null,
        "doing": doing})
}

fn open(extra: &Value) -> Value {
    let mut s = json!({"state": "OPEN", "draft": false, "checks": null, "review": null,
        "mergeable": "UNKNOWN", "headSha": "a"});
    for (k, v) in extra.as_object().into_iter().flatten() {
        s[k] = v.clone();
    }
    s
}

fn doing(state: &str, about: &Value) -> Value {
    json!({"state": state, "about": about, "runId": null, "askId": null})
}

fn rows_of(items: &[Value], failed: &Value) -> Vec<Row> {
    let prs = read(&json!({"items": items, "failed": failed}));
    let title = |id: &str| (id != "t_9").then(|| format!("任务 {id}"));
    let look = Look::default();
    rows(&prs, "t_1", &title, &look, unix_seconds(NOW).unwrap_or(0))
}

#[test]
fn what_waits_on_the_person_is_first_and_what_ended_last() {
    let merged = open(&json!({"state": "MERGED", "checks": "SUCCESS"}));
    let items = [
        item(1, &merged, &doing("none", &Value::Null)),
        item(
            2,
            &open(&json!({"draft": true, "checks": "PENDING", "mergeable": "MERGEABLE"})),
            &doing("watching", &Value::Null),
        ),
        item(
            3,
            &open(&json!({"checks": "FAILURE"})),
            &doing("working", &json!("ci")),
        ),
        item(
            4,
            &open(&json!({"mergeable": "CONFLICTING"})),
            &doing("nobody", &json!("conflict")),
        ),
    ];
    let failed = json!([{"taskId": "t_5", "askId": "a_1", "step": "push",
        "branch": "captain/t_5", "reason": "remote: denied\nmore"}]);
    let rows = rows_of(&items, &failed);
    let labels: Vec<String> = rows.iter().map(Row::label).collect();
    assert_eq!(
        labels,
        [
            "没推上去 · 任务 t_5 · 推送失败：remote: denied · 等你处理",
            "开着 · #4 PR 4 · acme/shop · 子任务「任务 t_4」 · 有冲突 · 没有 agent 在处理",
            "开着 · #3 PR 3 · acme/shop · 子任务「任务 t_3」 · CI 没过 · agent 正在修 CI",
            "草稿 · #2 PR 2 · acme/shop · 子任务「任务 t_2」 · CI 在跑 · 没有冲突 · 在盯着，3 分钟前看过",
            "已合并 · #1 PR 1 · acme/shop",
        ]
    );
    // Red is for the person: the check an agent is on is not.
    assert_eq!(rows[1].facts[0].1, Tone::NeedsYou);
    assert_eq!(rows[2].facts[0].1, Tone::Caution);
    assert!(rows[2].busy);
    assert_eq!(rows[0].act, Act::Handle("t_5".into()));
    assert_eq!(shown(&rows), 3);
    assert_eq!(more(&rows[3..]), "还有 2 个，其中 1 个已合并或关闭");
    let said: Vec<String> = summary(&rows).into_iter().map(|(t, _)| t).collect();
    assert_eq!(said, ["4 个 PR", "2 个等你", "1 个交给了 agent"]);
}

#[test]
fn one_pr_shows_whatever_its_state() {
    let merged = item(
        1,
        &open(&json!({"state": "MERGED"})),
        &doing("none", &Value::Null),
    );
    let rows = rows_of(&[merged], &json!([]));
    assert_eq!((shown(&rows), summary(&rows).len()), (1, 0));
    assert_eq!(shown(&rows_of(&[], &json!([]))), 0);
    assert_eq!(read(&json!("garbage")), Prs::default());
}

#[test]
fn says_when_github_cannot_be_read_and_when_only_the_merge_is_left() {
    let mut stale = item(1, &open(&json!({})), &doing("watching", &Value::Null));
    stale["sourceState"] = json!("backoff");
    stale["sourceError"] = json!("error connecting to api.github.com");
    let approved = item(
        2,
        &open(&json!({"review": "APPROVED"})),
        &doing("you", &json!("approved")),
    );
    let rows = rows_of(&[stale, approved], &json!([]));
    assert_eq!(rows[0].doing, Some(("等你合并".into(), Tone::NeedsYou)));
    assert_eq!(
        rows[1].doing,
        Some(("没读到最新的，这是 3 分钟前的状态".into(), Tone::Caution))
    );
    assert!(rows[1].refresh && rows[1].note.is_some());
    assert!(!rows[0].refresh);
}

/// Back online but signed out: the button kept saying "check the network" (found 12/23).
#[test]
fn refreshing_says_why_it_failed_this_time() {
    let mut stale = item(1, &open(&json!({})), &doing("watching", &Value::Null));
    stale["sourceState"] = json!("backoff");
    stale["sourceError"] = json!("error connecting to api.github.com");
    let prs = read(&json!({ "items": [stale], "failed": [] }));
    let note = |look: &Look| {
        let r = rows(&prs, "t_1", &|_| None, look, 0).remove(0);
        (r.note.map(|n| n.0).unwrap_or_default(), r.busy)
    };
    assert!(note(&Look::default()).0.contains("检查网络"));
    let failed = Some("To get started with GitHub CLI, please run:  gh auth login".into());
    let look = Look {
        busy: false,
        failed,
    };
    assert!(note(&look).0.contains("gh auth login"));
    let look = Look {
        busy: true,
        failed: None,
    };
    assert!(note(&look).1, "it shows that it is reading");
}

#[test]
fn an_approved_pr_waits_for_the_merge_even_without_a_card() {
    let ready = json!({"review": "APPROVED", "checks": "SUCCESS", "mergeable": "MERGEABLE"});
    let says = |extra: Value| {
        let mut s = open(&ready);
        for (k, v) in extra.as_object().into_iter().flatten() {
            s[k] = v.clone();
        }
        let rows = rows_of(&[item(1, &s, &doing("watching", &Value::Null))], &json!([]));
        rows[0].doing.clone().map(|(text, _)| text)
    };
    assert_eq!(says(json!({})).as_deref(), Some("等你合并"));
    for not_yet in [
        json!({"draft": true}),
        json!({"checks": "PENDING"}),
        json!({"mergeable": "UNKNOWN"}),
    ] {
        assert_eq!(says(not_yet).as_deref(), Some("在盯着，3 分钟前看过"));
    }
}

fn unread_row(error: &Value, look: &Look) -> Row {
    let mut p = item(1, &Value::Null, &doing("none", &Value::Null));
    p["title"] = Value::Null;
    p["sourceError"] = error.clone();
    let prs = read(&json!({"items": [p], "failed": []}));
    rows(&prs, "t_1", &|_| Some("重写登录".into()), look, 0).remove(0)
}

#[test]
fn an_unread_pr_has_its_tasks_name_and_says_why_and_what_to_do() {
    let idle = Look::default();
    assert_eq!(
        unread_row(&Value::Null, &idle).label(),
        "没读到 · #1 重写登录 · acme/shop · 还没从 GitHub 读到状态，点「刷新状态」再读一次。"
    );
    let busy = Look {
        busy: true,
        failed: None,
    };
    let r = unread_row(&json!("old reason"), &busy);
    assert_eq!(r.label(), "读取中 · #1 重写登录 · acme/shop");
    assert!(r.busy && r.refresh);
    let failed = Look {
        busy: false,
        failed: Some("gh auth login".into()),
    };
    let r = unread_row(&Value::Null, &failed);
    assert_eq!(r.state, ("读不到".into(), Tone::Caution));
    // What the daemon says about this PR goes before what the last look said about all of them.
    let r = unread_row(
        &json!("Resource protected by organization SAML enforcement."),
        &failed,
    );
    assert!(r.label().contains("gh auth refresh"), "{}", r.label());
}

#[test]
fn reasons_are_explained() {
    let at = |reason: &str| unread::explain(reason);
    assert!(at("gh api graphql failed (4): please run:  gh auth login").contains("gh auth login"));
    assert!(
        at("gh api graphql failed (-1): No such file or directory (os error 2)").contains("brew")
    );
    assert!(
        at("Could not resolve to a Repository with the name 'o/r'. (gh is signed in as luke)")
            .starts_with("gh 登录的是 luke，")
    );
    assert!(at("error connecting to api.github.com").starts_with("连不上"));
    assert_eq!(
        at("the association is odd\nmore"),
        "GitHub 没读到：the association is odd"
    );
}

#[test]
fn a_review_that_was_answered_waits_for_the_reviewer_not_for_the_person() {
    let pr = item(
        1,
        &open(&json!({"review": "CHANGES_REQUESTED"})),
        &doing("watching", &json!("review")),
    );
    let rows = rows_of(&[pr], &json!([]));
    assert_eq!(
        rows[0].doing,
        Some(("改好了，等审阅者再看".into(), Tone::Muted))
    );
    assert!(!summary(&rows).iter().any(|(t, _)| t.contains("等你")));
}

#[test]
fn what_ends_a_task_says_which_of_its_prs_stay_open() {
    let prs = |items: &[Value]| still_open(&json!({"items": items, "failed": []}));
    let none = doing("none", &Value::Null);
    let (up, merged) = (open(&json!({})), open(&json!({"state": "MERGED"})));
    assert_eq!(
        prs(&[item(1, &merged, &none), item(2, &Value::Null, &none)]),
        ""
    );
    let one = prs(&[item(1, &merged, &none), item(3, &up, &none)]);
    assert!(one.contains("PR acme/shop#3 在 GitHub 上还开着"), "{one}");
    let two = prs(&[item(3, &up, &none), item(4, &up, &none)]);
    assert!(two.contains("2 个 PR") && two.contains("#3"), "{two}");

    let of = |method, params| left_open_by(&Call::new(method, params, ""));
    let task = Some("t_1".to_owned());
    assert_eq!(of("task.archive", json!({"id": "t_1"})), task);
    assert_eq!(of("task.delete", json!({"id": "t_1"})), task);
    let set = |intent: &str| json!({"id": "t_1", "patch": {"intent": intent}});
    assert_eq!(of("task.update", set("cancelled")), task);
    assert_eq!(of("task.update", set("done")), None);
    assert_eq!(of("run.stop", json!({"id": "r_1"})), None);
}
