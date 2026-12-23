use serde_json::json;

use super::*;
use captain_protocol::{CaptainError, ErrorCode};

use crate::views::task::fixtures::{get, tree, with_run};
use crate::views::task::sequence::{Sequence, Step};

fn shape(calls: &[Call]) -> Vec<&str> {
    calls.iter().map(|c| c.method).collect()
}

#[test]
fn rerun_starts_stops_first_or_reopens_first() {
    let mut d = tree();
    let n = get(&d, "t_3").clone();
    assert_eq!(rerun_title(&d, &n), "用这个模型重跑");
    let calls = rerun(&d, &n, " sonnet ");
    assert_eq!(shape(&calls), ["run.start"]);
    assert_eq!(calls[0].params, json!({"taskId": "t_3", "model": "sonnet"}));
    assert!(rerun(&d, &n, "  ").is_empty());

    with_run(&mut d, "t_3", "r_1", "opus");
    let n = get(&d, "t_3").clone();
    assert_eq!(rerun_default(&d, &n), "opus");
    assert!(rerun_title(&d, &n).starts_with("停掉"));
    let calls = rerun(&d, &n, "haiku");
    assert_eq!(shape(&calls), ["run.stop", "run.start"]);
    assert!(calls[0].confirmed);

    // #265: a finished task is reopened with the model on it; the scheduler may start it first.
    d.nodes[3].intent = "done".into();
    let n = get(&d, "t_3").clone();
    let calls = rerun(&d, &n, "haiku");
    assert_eq!(shape(&calls), ["task.update", "run.start"]);
    assert_eq!(
        calls[0].params,
        json!({"id": "t_3", "expectVersion": 3, "patch": {"intent": "todo", "model": "haiku"}})
    );
    assert_eq!(calls[1].tolerate, Some("already has a worker running"));
}

#[test]
fn a_tree_is_rerun_by_a_leader() {
    let mut d = tree();
    let calls = rerun(&d, get(&d, "t_1"), "opus");
    assert_eq!(
        calls[0].params,
        json!({"taskId": "t_1", "role": "leader", "model": "opus"})
    );
    // Paused or finished with work left: opening it is enough, the scheduler starts its leader.
    for intent in ["blocked", "cancelled"] {
        d.nodes[0].intent = intent.into();
        let calls = rerun(&d, get(&d, "t_1"), "opus");
        assert_eq!(shape(&calls), ["task.update"], "{intent}");
        assert!(!calls[0].ok.is_empty());
    }
    for n in &mut d.nodes {
        n.intent = "done".into();
    }
    let calls = rerun(&d, get(&d, "t_1"), "opus");
    assert_eq!(shape(&calls), ["task.update", "run.start"]);
    assert_eq!(calls[1].params["role"], "leader");
}

#[test]
fn rerun_defaults_to_the_tasks_model_without_a_run() {
    let mut d = tree();
    d.nodes[3].model = Some("sonnet".into());
    assert_eq!(rerun_default(&d, get(&d, "t_3")), "sonnet");
    assert_eq!(rerun_default(&d, get(&d, "t_2")), "");
}

#[test]
fn child_needs_a_title() {
    let d = tree();
    assert!(child(get(&d, "t_1"), "  ").is_none());
    let c = child(get(&d, "t_1"), " 写测试 ").unwrap_or_else(|| unreachable!());
    assert_eq!(c.params, json!({"title": "写测试", "parentId": "t_1"}));
    assert!(!c.ok.contains("重新打开"));
    // It was "added" and then never ran, without a word.
    let mut paused = get(&d, "t_1").clone();
    paused.intent = "blocked".into();
    let c = child(&paused, "写测试").unwrap_or_else(|| unreachable!());
    assert!(c.ok.contains("继续后才会开始"), "{}", c.ok);
}

#[test]
fn edit_writes_only_what_changed() {
    let mut d = tree();
    d.nodes[3].brief = "旧的".into();
    d.nodes[3].model = Some("opus".into());
    let n = get(&d, "t_3").clone();
    let mut e = Edit::of(&n);
    assert!(save(&n, 3, &e, false).is_none());
    e.brief = "第一行\r\n第二行  ".into();
    e.model = String::new();
    e.effort = "high".into();
    let c = save(&n, 3, &e, false).unwrap_or_else(|| unreachable!());
    assert_eq!(
        c.params,
        json!({"id": "t_3", "expectVersion": 3,
            "patch": {"brief": "第一行\n第二行", "model": null, "effort": "high"}})
    );
    // The agent at work was thought to have switched: it said only "saved".
    assert!(!c.ok.contains("重跑才换"));
    let ok = |e: &Edit| save(&n, 3, e, true).unwrap_or_else(|| unreachable!()).ok;
    assert!(ok(&e).contains("重跑才换"));
    (e.model, e.effort) = ("opus".into(), Edit::of(&n).effort);
    assert!(!ok(&e).contains("重跑才换"));
}

#[test]
fn edit_refuses_an_empty_title_or_unknown_effort() {
    let d = tree();
    let n = get(&d, "t_3");
    let mut e = Edit::of(n);
    e.title = " ".into();
    assert_eq!(edit_problem(&e), Some("标题不能空"));
    assert!(save(n, 3, &e, false).is_none());
    e.title = "好".into();
    e.effort = "huge".into();
    assert!(edit_problem(&e).is_some());
    e.effort = "max".into();
    assert!(edit_problem(&e).is_none());
    e.title = "长".repeat(201);
    assert!(edit_problem(&e).is_some());
}

// Rerun through the call runner's rules: stop first, and reopen tolerates a racing start.
#[test]
fn a_failure_stops_the_rest() {
    let mut d = tree();
    with_run(&mut d, "t_3", "r_1", "opus");
    let mut s = Sequence::new(rerun(&d, get(&d, "t_3"), "haiku"));
    let step = s.answer(Err(&err("run r_1 already ended")));
    assert_eq!(
        step,
        Step::Failed("停不下运行：run r_1 already ended".into())
    );
    assert!(s.next().is_none(), "run.start is not sent");
}

#[test]
fn a_tolerated_error_counts_as_success() {
    let mut d = tree();
    d.nodes[3].intent = "done".into();
    let mut s = Sequence::new(rerun(&d, get(&d, "t_3"), "haiku"));
    assert_eq!(s.answer(Ok(())), Step::More);
    let step = s.answer(Err(&err("t_3 already has a worker running")));
    assert_eq!(step, Step::Done("已重新打开，用 haiku 重跑：好了".into()));
}

fn err(msg: &str) -> CaptainError {
    CaptainError::new(ErrorCode::Conflict, msg)
}

#[test]
fn a_subtask_added_to_a_finished_task_says_that_it_opens_again() {
    let mut d = tree();
    let said = |n: &Node| child(n, "x").unwrap().ok;
    d.nodes[0].intent = "todo".into();
    assert!(!said(&d.nodes[0]).contains("重新打开"));
    d.nodes[0].intent = "done".into();
    assert!(said(&d.nodes[0]).contains("重新打开"));
}
