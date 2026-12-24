#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::collections::HashMap;

use super::super::data::fixtures::node;
use super::super::data::{Plan, PlanDoc, ReviewAsk};
use super::super::parts::{Decision, Parts};
use super::*;

fn decision(question: &str, choice: &str) -> Decision {
    Decision {
        question: Some(question.into()),
        choice: choice.into(),
        ..Decision::default()
    }
}

fn plan(prose: &str, decisions: Vec<Decision>) -> PlanData {
    let parts = Parts {
        decisions,
        ..Parts::default()
    };
    let mut root = node("t", None, "登录");
    root.pr_per_subtask = Some(true);
    PlanData {
        root_id: "t".into(),
        nodes: vec![
            root,
            node("a", Some("t"), "后端"),
            node("b", Some("t"), "前端"),
            node("c", Some("t"), "文档"),
        ],
        doc: Some(PlanDoc {
            plan: Some(Plan {
                prose: prose.into(),
                parts: Some(parts),
                ..Plan::default()
            }),
            ..PlanDoc::default()
        }),
        reviews: vec![ReviewAsk::default()],
        loaded: true,
        ..PlanData::default()
    }
}

fn said(was: &PlanData, now: &PlanData) -> Vec<String> {
    let none = HashMap::new();
    let read = Read::of(was, &none).unwrap();
    facts(&read, now, &read.changes(now, &none))
}

#[test]
fn a_regrouped_plan_says_so_in_numbers() {
    let was = plan("x", vec![decision("存哪里？", "SQLite")]);
    assert!(said(&was, &was).is_empty());
    let new = vec![decision("存哪里？", "文件"), decision("要缓存吗？", "不要")];
    let mut now = plan("y", new);
    now.nodes[0].pr_per_subtask = Some(false);
    now.nodes[2].parent_id = Some("a".into());
    now.nodes[3].brief = "只写用法".into();
    now.nodes.push(node("d", Some("a"), "接口"));
    assert_eq!(
        said(&was, &now),
        [
            "PR：3 个 → 1 个",
            "任务：加了 1 个，换了位置 1 个，改了 1 个",
            "决定：存哪里？ 现在写的是「文件」；新加了 1 个",
        ]
    );
}

#[test]
fn words_alone_are_said_to_be_only_words() {
    let was = plan("x", Vec::new());
    assert_eq!(
        said(&was, &plan("y", Vec::new())),
        ["只改了计划正文的文字，任务没变"]
    );
}

#[test]
fn a_decision_that_is_gone_is_named() {
    let all = || {
        vec![
            decision("存哪里？", "SQLite"),
            decision("要缓存吗？", "不要"),
            decision("重试几次？", "不要"),
        ]
    };
    let was = plan("x", all());
    let left = |n: usize| plan("y", all().into_iter().take(n).collect());
    assert_eq!(said(&was, &left(2)), ["决定：去掉了「重试几次？」"]);
    assert_eq!(said(&was, &left(1)), ["决定：去掉了 2 个"]);

    let mut asked = all();
    asked[2].question = Some("失败了重试几次？".into());
    assert_eq!(said(&was, &plan("y", asked)), ["决定：新加了 1 个"]);
}

#[test]
fn an_option_in_other_words_is_not_another_choice() {
    let of = |choice: &str| plan(choice, vec![decision("过期的怎么标？", choice)]);
    let with = |choice: &str, other: &str| {
        let mut d = decision("过期的怎么标？", choice);
        d.alternative = Some(other.into());
        plan(choice, vec![d])
    };
    let was = of("大写文字，并排到最前");
    assert_eq!(
        said(&was, &of("写「已过期」，并排到最前")),
        ["决定：过期的怎么标？ 现在写的是「写「已过期」，并排到最前」"]
    );
    assert_eq!(
        said(&with("大写", "变红"), &with("变红", "大写")),
        ["决定：过期的怎么标？ 现在是「变红」"]
    );
}

#[test]
fn a_task_moved_and_changed_counts_as_both() {
    let was = plan("x", Vec::new());
    let mut now = was.clone();
    now.nodes[2].parent_id = Some("a".into());
    now.nodes[3].parent_id = Some("a".into());
    now.nodes[3].brief = "只写用法".into();
    now.nodes[0].pr_per_subtask = Some(false);
    let mut one = was.clone();
    one.nodes[0].pr_per_subtask = Some(false);
    assert_eq!(said(&one, &now), ["任务：换了位置 2 个，改了 1 个"]);
}
