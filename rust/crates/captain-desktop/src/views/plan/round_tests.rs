#![allow(clippy::unwrap_used)]

use super::super::data::fixtures::node;
use super::super::data::{Comment, Field};
use super::*;

const NOW: i64 = 1_798_000_000;

fn at(secs_ago: i64) -> String {
    let t = jiff::Timestamp::from_second(NOW - secs_ago).unwrap();
    format!("{t:.3}")
}

/// `(who, seconds ago)` in order.
fn thread(id: &str, said: &[(&str, i64)]) -> Thread {
    let answered = said.last().is_some_and(|(who, _)| *who != "user");
    Thread {
        spot: None,
        id: id.into(),
        task_id: "t".into(),
        field: Field::Node,
        quote: String::new(),
        anchor: None,
        label: None,
        state: if answered { "resolved" } else { "open" }.into(),
        comments: said
            .iter()
            .map(|(who, ago)| Comment {
                author: (*who).into(),
                body: "分成几层".into(),
                created_at: at(*ago),
                ..Comment::default()
            })
            .collect(),
    }
}

fn plan(threads: Vec<Thread>) -> PlanData {
    let review = ReviewAsk {
        id: "a_1".into(),
        kind: "plan_review".into(),
        created_at: at(4000),
        ..ReviewAsk::default()
    };
    PlanData {
        root_id: "t".into(),
        nodes: vec![node("t", None, "登录")],
        reviews: vec![review],
        threads,
        ..PlanData::default()
    }
}

fn returned(mut d: PlanData, ago: i64) -> PlanData {
    let mut ask = d.reviews.remove(0);
    ask.answer = Some("先做后端".into());
    ask.answered_at = Some(at(ago));
    d.answered = vec![ask];
    d
}

const WORKS: Writer = Writer {
    at_work: true,
    captain: false,
    signal_at: Some(NOW),
    ended_at: None,
};
const RESTS: Writer = Writer {
    at_work: false,
    captain: false,
    signal_at: Some(NOW - 60),
    ended_at: None,
};

fn head(d: &PlanData, w: Writer) -> Option<String> {
    round(d, w, NOW).map(|r| r.lines(&w, NOW).remove(0))
}

#[test]
fn the_writer_at_work_on_comments_says_how_far_it_is() {
    let d = plan(vec![
        thread("ct_1", &[("user", 200), ("run:r_1", 30)]),
        thread("ct_2", &[("user", 180)]),
        // Settled long before: not of this round.
        thread("ct_3", &[("user", 900), ("run:r_1", 800)]),
    ]);
    let r = round(&d, WORKS, NOW).unwrap();
    assert_eq!((r.stage, r.comments, r.answered), (Stage::Working, 2, 1));
    let want = [
        "负责人正在按你的 2 条评论改计划",
        "已回答 1 条，还有 1 条",
        "3 分钟前你发的。改好了会提醒你，改完才能批准",
    ];
    assert_eq!(r.lines(&WORKS, NOW), want);
}

#[test]
fn a_comment_just_written_is_on_its_way_and_joins_the_work_under_way() {
    let d = plan(vec![thread("ct_1", &[("user", 5)])]);
    assert_eq!(head(&d, RESTS).unwrap(), "正在把你的 1 条评论交给负责人");
    let d = plan(vec![
        thread("ct_1", &[("user", 300)]),
        thread("ct_2", &[("user", 5)]),
    ]);
    assert_eq!(head(&d, WORKS).unwrap(), "负责人正在按你的 2 条评论改计划");
}

#[test]
fn a_writer_that_stopped_says_what_is_left() {
    let d = plan(vec![
        thread("ct_1", &[("user", 200), ("run:r_1", 100)]),
        thread("ct_2", &[("user", 190)]),
    ]);
    let stopped = "负责人停下来了，你还有 1 条评论没回答";
    assert_eq!(head(&d, RESTS).unwrap(), stopped);
    assert_eq!(head(&d, Writer::default()).unwrap(), stopped);
    // Between two turns, and right after the comments went over, nothing has stopped.
    let between = Writer {
        signal_at: Some(NOW - 3),
        ..RESTS
    };
    assert_eq!(round(&d, between, NOW).unwrap().stage, Stage::Handing);
    let d = plan(vec![thread("ct_1", &[("user", 20)])]);
    assert_eq!(round(&d, RESTS, NOW).unwrap().stage, Stage::Handing);
}

#[test]
fn all_answered_is_no_round_once_the_turn_is_over() {
    let d = plan(vec![thread("ct_1", &[("user", 200), ("run:r_1", 20)])]);
    assert_eq!(round(&d, RESTS, NOW), None);
    let r = round(&d, WORKS, NOW).unwrap();
    assert_eq!(
        r.lines(&WORKS, NOW),
        [
            "你的 1 条评论都回答了，负责人正在收尾",
            "它停下来后就能批准"
        ]
    );
    // At work an hour later: on something else.
    let d = plan(vec![thread("ct_1", &[("user", 3900), ("run:r_1", 3600)])]);
    assert_eq!(round(&d, WORKS, NOW), None);
    assert_eq!(round(&plan(Vec::new()), WORKS, NOW), None);
}

#[test]
fn a_plan_sent_back_is_told_until_it_comes_again() {
    let d = returned(plan(vec![thread("ct_1", &[("user", 50)])]), 40);
    assert_eq!(
        head(&d, WORKS).unwrap(),
        "负责人正在按你的要求和 1 条评论改计划"
    );
    assert_eq!(
        head(&d, RESTS).unwrap(),
        "负责人停下来了，改好的计划还没交上来"
    );
    let just = returned(plan(Vec::new()), 4);
    assert_eq!(head(&just, RESTS).unwrap(), "正在把你的要求交过去");
    let mut again = d.clone();
    again.reviews = plan(Vec::new()).reviews;
    again.threads.clear();
    assert_eq!(round(&again, WORKS, NOW), None);
    let mut approved = just;
    approved.answered[0].answer = Some("approved".into());
    assert_eq!(round(&approved, RESTS, NOW), None);
}

#[test]
fn a_paused_or_approved_plan_has_no_round() {
    let mut d = plan(vec![thread("ct_1", &[("user", 300)])]);
    d.nodes[0].intent = "blocked".into();
    assert_eq!(round(&d, RESTS, NOW), None);
    d.nodes[0].intent = "todo".into();
    d.nodes[0].phase = "approved".into();
    assert_eq!(round(&d, RESTS, NOW), None);
}

#[test]
fn going_on_names_what_was_left() {
    let d = plan(vec![
        thread("ct_1", &[("user", 300)]),
        thread("ct_2", &[("user", 300), ("run:r_1", 200)]),
    ]);
    let a = go_on(&d, Some("r_1"));
    assert_eq!(
        (a.call.method, a.call.params["id"].as_str()),
        ("run.send", Some("r_1"))
    );
    let text = a.call.params["text"].as_str().unwrap();
    assert!(
        text.contains("- ct_1: 分成几层") && !text.contains("ct_2"),
        "{text}"
    );
    assert!(
        !text.contains("plan submit"),
        "its review is still open: {text}"
    );

    let a = go_on(&returned(d, 100), None);
    assert_eq!(a.call.method, "run.start");
    let text = a.call.params["brief"].as_str().unwrap();
    assert!(
        text.contains("先做后端") && text.contains("capi plan submit t "),
        "{text}"
    );
}

#[test]
fn a_leader_that_ended_before_it_handed_the_plan_in_can_go_on() {
    let ended = |ago| Writer {
        ended_at: Some(NOW - ago),
        ..RESTS
    };
    let mut d = plan(vec![]);
    assert_eq!(round(&d, ended(60), NOW), None, "its plan waits");
    d.reviews.clear();
    assert_eq!(round(&d, RESTS, NOW), None);
    assert_eq!(round(&d, ended(2), NOW), None, "the next one may start");
    let r = round(&d, ended(60), NOW).unwrap();
    let want = [
        "负责人停下来了，计划还没交上来",
        "点「让它继续」，它会接着原来的对话做",
    ];
    assert_eq!(r.lines(&RESTS, NOW), want);
    let handing = Round {
        stage: Stage::Handing,
        ..r
    };
    assert_eq!(handing.lines(&RESTS, NOW), ["正在让负责人接着写计划"]);
    let a = go_on(&d, Some("r_1"));
    let text = a.call.params["text"].as_str();
    assert_eq!(text, Some("接着写这份计划，写好了交上来等我批准。"));
}
