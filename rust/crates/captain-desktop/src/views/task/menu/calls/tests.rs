use serde_json::json;

use super::*;
use crate::store::model::Ask;
use crate::views::task::fixtures::{get, tree, with_run};

#[test]
fn eval_opens_the_trial_tab() {
    let d = tree();
    assert_eq!(action(&d, get(&d, "t_3"), Item::Eval), Action::OpenTrial);
    assert_eq!(
        action(&d, get(&d, "t_3"), Item::Browser),
        Action::OpenBrowser
    );
}
#[test]
fn stopping_and_throwing_away_ask_first_the_rest_do_not() {
    let mut d = tree();
    let n = get(&d, "t_3").clone();
    assert!(confirm(&d, &n, Item::Start).is_none());
    assert!(confirm(&d, &n, Item::Done).is_none());
    assert!(confirm(&d, &n, Item::Cancel).is_some());
    with_run(&mut d, "t_3", "r_1", "opus");
    let n = get(&d, "t_3").clone();
    let stop = confirm(&d, &n, Item::Stop);
    assert!(stop.is_some_and(|c| c.text.contains("打断")));
    assert!(confirm(&d, &n, Item::Done).is_some_and(|c| c.text.contains("停掉")));
}

#[test]
fn delete_previews_with_a_dry_run_unless_runs_must_stop_first() {
    let mut d = tree();
    let c = confirm(&d, get(&d, "t_2"), Item::Delete);
    let c = c.unwrap_or_else(|| unreachable!());
    // It names the task and how many subtasks go with it.
    let t2 = get(&d, "t_2").title.clone();
    assert!(
        c.text.contains(&format!("「{t2}」和它的 1 个子任务")),
        "{}",
        c.text
    );
    let leaf = confirm(&d, get(&d, "t_3"), Item::Archive).unwrap_or_else(|| unreachable!());
    assert!(!leaf.text.contains("子任务"), "{}", leaf.text);
    let p = c.preview.unwrap_or_else(|| unreachable!());
    assert!(p.dry_run);
    assert_eq!(p.params, json!({"id": "t_2"}));
    with_run(&mut d, "t_4", "r_9", "haiku");
    let c = confirm(&d, get(&d, "t_2"), Item::Delete).unwrap_or_else(|| unreachable!());
    assert!(c.preview.is_none());
    assert!(c.text.contains("先停掉 1 个运行"));
}

#[test]
fn a_finished_subtasks_merged_changes_are_said_to_stay() {
    let mut d = tree();
    let says = |d: &Data, id: &str, item| {
        confirm(d, get(d, id), item).is_some_and(|c| c.text.contains("不会撤掉"))
    };
    for n in &mut d.nodes {
        n.intent = "todo".into();
        n.verdict = None;
    }
    assert!(!says(&d, "t_3", Item::Delete) && !says(&d, "t_3", Item::Cancel));
    for n in &mut d.nodes {
        n.intent = "done".into();
    }
    assert!(says(&d, "t_3", Item::Delete) && says(&d, "t_3", Item::Cancel));
    assert!(!says(&d, "t_1", Item::Delete), "it has no parent");
}

#[test]
fn delete_stops_the_subtrees_runs_then_deletes() {
    let mut d = tree();
    with_run(&mut d, "t_4", "r_9", "haiku");
    with_run(&mut d, "t_3", "r_8", "haiku");
    let Action::Calls(calls) = action(&d, get(&d, "t_2"), Item::Delete) else {
        unreachable!()
    };
    let shape: Vec<(&str, bool)> = calls.iter().map(|c| (c.method, c.confirmed)).collect();
    assert_eq!(shape, [("run.stop", true), ("task.delete", true)]);
    assert_eq!(calls[0].params, json!({"id": "r_9", "force": true}));
    assert_eq!(calls[1].params, json!({"id": "t_2"}));
}

#[test]
fn state_changes_write_the_intent_against_the_version() {
    let mut d = tree();
    with_run(&mut d, "t_3", "r_1", "opus");
    let Action::Calls(calls) = action(&d, get(&d, "t_3"), Item::Done) else {
        unreachable!()
    };
    assert_eq!(calls[0].method, "task.update");
    assert_eq!(
        calls[0].params,
        json!({"id": "t_3", "expectVersion": 3, "patch": {"intent": "done"}})
    );
    assert!(calls[0].ok.contains("运行会被停掉"));
    let Action::Calls(stop) = action(&d, get(&d, "t_3"), Item::Stop) else {
        unreachable!()
    };
    assert_eq!((stop[0].method, stop[0].confirmed), ("run.stop", true));
    assert_eq!(stop[0].params, json!({"id": "r_1"}));
}

#[test]
fn archive_stops_runs_and_keeps_uncommitted_work() {
    let d = tree();
    let Action::Calls(a) = action(&d, get(&d, "t_1"), Item::Archive) else {
        unreachable!()
    };
    assert_eq!(a[0].params, json!({"id": "t_1", "stopRuns": true}));
    assert!(!a[0].confirmed);
    // One entry: nothing to choose, since uncommitted work is kept (Luke 12/22).
    let c = confirm(&d, get(&d, "t_1"), Item::Archive).unwrap_or_else(|| unreachable!());
    assert!(c.text.contains("没提交的改动也会留着"), "{}", c.text);
    assert!(!Item::Archive.destructive());
}

#[test]
fn archive_says_that_open_questions_are_closed() {
    let mut d = tree();
    let ask = |task: &str, author: &str| Ask {
        task_id: Some(task.into()),
        kind: "question".into(),
        author: author.into(),
        state: "open".into(),
        ..Ask::default()
    };
    d.loose_asks = vec![ask("t_3", "worker"), ask("t_3", "system")];
    let says = |d: &Data, id: &str| confirm(d, get(d, id), Item::Archive).unwrap().text;
    assert!(says(&d, "t_1").contains("还没回答的 1 个问题会关掉"));
    d.loose_asks.remove(0);
    assert!(!says(&d, "t_1").contains("问题"), "a card of Captain's own");
}

#[test]
fn the_ui_menu_has_separators_ids_and_confirms() {
    use crate::ui::menu::Entry as UiEntry;
    let mut d = tree();
    with_run(&mut d, "t_3", "r_1", "opus");
    let m = ui_menu(&d, get(&d, "t_3"));
    assert!(m.clashing_keys().is_empty());
    let seps = m
        .entries
        .iter()
        .filter(|e| matches!(e, UiEntry::Separator))
        .count();
    assert_eq!(seps, 3);
    assert_eq!(m.by_key("s").map(|i| i.id), Some("stop"));
    assert!(m.by_key("s").is_some_and(|i| i.confirm.is_some()));
    assert!(m.by_key("v").is_some_and(|i| i.confirm.is_none()));
    assert_eq!(Item::from_id("archive"), Some(Item::Archive));
    assert_eq!(Item::from_id("nope"), None);
    // Eval on a parent is greyed: its key picks nothing.
    let m = ui_menu(&d, get(&d, "t_1"));
    assert!(m.by_key("p").is_none());
    // ...and says why under its label (Mac mini 12/21: the reason was dropped).
    let eval = m.items().find(|i| i.id == "eval");
    assert!(
        eval.and_then(|i| i.why_disabled.as_deref())
            .is_some_and(|w| w.starts_with("评测只对叶子任务"))
    );
}

#[test]
fn cancel_names_the_tasks_that_wait_on_it_and_the_runs_it_stops() {
    let mut d = tree();
    d.deps.push(crate::views::task::fixtures::dep("t_3", "t_2"));
    with_run(&mut d, "t_4", "r_1", "opus");
    let waits = get(&d, "t_2").title.clone();
    let c = confirm(&d, get(&d, "t_3"), Item::Cancel).unwrap_or_else(|| unreachable!());
    assert!(
        c.text.contains(&format!("「{waits}」 在等它")),
        "{}",
        c.text
    );
    // Cancelling the parent stops its subtree's runs too (#665).
    let c = confirm(&d, get(&d, "t_2"), Item::Cancel).unwrap_or_else(|| unreachable!());
    assert!(c.text.contains("1 个运行会被停掉"), "{}", c.text);
}

#[test]
fn a_top_level_task_waiting_on_it_is_not_promised_to_start() {
    let mut d = tree();
    d.nodes
        .push(crate::views::task::fixtures::get(&tree(), "t_1").clone());
    if let Some(n) = d.nodes.last_mut() {
        n.id = "t_9".into();
        n.title = "Y".into();
    }
    d.deps.push(crate::views::task::fixtures::dep("t_1", "t_9"));
    let c = confirm(&d, get(&d, "t_1"), Item::Cancel).unwrap_or_else(|| unreachable!());
    assert!(c.text.contains("「Y」 在等它"), "{}", c.text);
    assert!(!c.text.contains("直接开始"), "{}", c.text);
    assert!(c.text.contains("启动运行"), "{}", c.text);
}
