use captain_protocol::{Api, ErrorCode};

use super::super::data::fixtures::node;
use super::super::data::{Comment, PlanData};
use super::*;

fn ask(body: &str) -> ReviewAsk {
    ReviewAsk {
        id: "a_0001".into(),
        task_id: Some("t_0001".into()),
        kind: "plan_review".into(),
        author: "captain".into(),
        body: body.into(),
        ..ReviewAsk::default()
    }
}

/// Every call this module makes must be one the daemon accepts.
pub(in crate::views::plan) fn valid(a: &Action) {
    let api = Api::get().unwrap_or_else(|e| unreachable!("{e:?}"));
    if let Err(e) = api.check_params(a.call.method, &a.call.params) {
        unreachable!("{} {}: {e:?}", a.call.method, a.call.params);
    }
}

pub(in crate::views::plan) fn tree() -> PlanData {
    let mut d = PlanData {
        root_id: "t_0001".into(),
        nodes: vec![
            node("t_0001", None, "登录改版"),
            node("t_0002", Some("t_0001"), "后端"),
            node("t_0003", Some("t_0002"), "接口"),
            node("t_0004", Some("t_0001"), "前端"),
        ],
        ..PlanData::default()
    };
    for n in &mut d.nodes {
        n.version = 3;
    }
    d
}

#[test]
fn approve_and_send_back() {
    let d = tree();
    let root = &d.nodes[0];
    let mut c = approve(&d, root);
    // It names whole ids, as the daemon gives them.
    let whole = c
        .call
        .params
        .to_string()
        .replace("t_000", &format!("t_{}", "0".repeat(31)));
    c.call.params = serde_json::from_str(&whole).unwrap_or_default();
    valid(&c);
    assert_eq!(c.call.params["expectVersion"], 3);
    let own = ask("请审核");
    assert!(!can_send_back(&own));
    assert!(send_back(&own, "改一下").is_none());
    let captains = ask(&format!("请审核\n{SEND_BACK}"));
    assert!(send_back(&captains, "  ").is_none());
    let c = send_back(&captains, " 加个回滚 ").unwrap_or_else(|| unreachable!());
    valid(&c);
    assert_eq!(c.call.params["text"], "加个回滚");
}

#[test]
fn only_options_can_be_picked() {
    let mut d = tree();
    assert!(pick(&d.nodes[1]).is_none());
    d.nodes[1].is_option = true;
    let c = pick(&d.nodes[1]).unwrap_or_else(|| unreachable!());
    valid(&c);
    valid(&check(&d.nodes[0]));
}

#[test]
fn comments_replies_and_resolving() {
    let q = Quote {
        task_id: "t_0002".into(),
        field: super::super::data::Field::Brief,
        quote: "重试".into(),
        prefix: String::new(),
        suffix: "三次".into(),
    };
    assert!(comment(&q, " ").is_none());
    valid(&comment(&q, "五次吧").unwrap_or_else(|| unreachable!()));
    valid(&comment_node("t_0002", "拆开").unwrap_or_else(|| unreachable!()));
    let mut t = Thread {
        id: "ct_0001".into(),
        task_id: "t_0002".into(),
        field: super::super::data::Field::Brief,
        quote: "重试".into(),
        anchor: None,
        label: None,
        state: "open".into(),
        comments: vec![Comment::default()],
    };
    valid(&reply(&t, "好").unwrap_or_else(|| unreachable!()));
    assert_eq!(toggle_resolved(&t).call.method, "comment.resolve");
    t.state = "resolved".into();
    assert_eq!(toggle_resolved(&t).call.method, "comment.reopen");
}

#[test]
fn approve_refusal_names_each_node() {
    let d = tree();
    let c = approve(&d, &d.nodes[0]);
    let mut e = CaptainError::new(ErrorCode::Validation, "plan has problems");
    e.body.data = Some(json!({"problems": [
        {"problem": "no_brief", "message": "\"后端\" has no brief"},
        {"problem": "deadlock", "message": "cycle"}
    ]}));
    assert_eq!(
        refusal(&c, &e),
        "批准被拒：「后端」缺说明；依赖成环，永远开始不了"
    );
    let other = check(&d.nodes[1]);
    assert_eq!(
        refusal(&other, &CaptainError::new(ErrorCode::Conflict, "stale")),
        "计划检查失败：stale"
    );
}

#[test]
fn a_deadlock_refusal_is_in_words_with_titles() {
    let a = action("移动", "已移动", "task.move", json!({}));
    let e = CaptainError::new(
        ErrorCode::Validation,
        r#"this move would deadlock with the task tree: "写测试", "部署" could never start"#,
    );
    assert_eq!(
        refusal(&a, &e),
        "移动失败：会卡死，「写测试」「部署」永远开始不了（上级要等子任务都做完，子任务就不能再等上级）"
    );
    let bare = CaptainError::new(
        ErrorCode::Validation,
        "this move would deadlock with the task tree: t_1 could never start",
    );
    assert!(refusal(&a, &bare).starts_with("移动失败：会卡死，有任务永远开始不了"));
}
