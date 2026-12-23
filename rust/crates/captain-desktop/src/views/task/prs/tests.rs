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
    rows(&prs, "t_1", &title, unix_seconds(NOW).unwrap_or(0))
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
    let mut unread = item(1, &Value::Null, &doing("none", &Value::Null));
    unread["title"] = Value::Null;
    let rows = rows_of(&[unread], &json!([]));
    assert_eq!(
        rows[0].label(),
        "未知 · #1 · acme/shop · 还没从 GitHub 读到状态"
    );
    assert_eq!(
        rows[0].unread.as_deref(),
        Some("https://github.com/acme/shop/pull/1")
    );
    assert_eq!(shown(&rows_of(&[], &json!([]))), 0);
    assert_eq!(read(&json!("garbage")), Prs::default());
}

#[test]
fn says_when_github_cannot_be_read_and_when_only_the_merge_is_left() {
    let mut stale = item(1, &open(&json!({})), &doing("watching", &Value::Null));
    stale["sourceState"] = json!("backoff");
    let approved = item(
        2,
        &open(&json!({"review": "APPROVED"})),
        &doing("you", &json!("approved")),
    );
    let rows = rows_of(&[stale, approved], &json!([]));
    assert_eq!(rows[0].doing, Some(("等你合并".into(), Tone::NeedsYou)));
    assert_eq!(
        rows[1].doing,
        Some(("读不到 GitHub，这是3 分钟前的状态".into(), Tone::Caution))
    );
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
